use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use uuid::Uuid;
use windive_core::{
    build_decision_prompt, model_supports_vision, AcpAgentInfo, ProviderKind, TurnRequest,
};

const CLI_ACP_TIMEOUT_SECS: u64 = 120;
const CLI_PROBE_TIMEOUT_SECS: u64 = 10;
const LOCAL_PROXY_CONNECT_TIMEOUT_MS: u64 = 150;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[cfg(windows)]
const CLI_EXTENSIONS: &[&str] = &[".exe", ".cmd", ".bat", ""];
#[cfg(not(windows))]
const CLI_EXTENSIONS: &[&str] = &["", ".exe", ".cmd", ".bat"];

fn windows_search_dirs() -> Vec<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(path_var) = std::env::var("PATH") {
        search_dirs.extend(std::env::split_paths(&path_var));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        search_dirs.push(Path::new(&appdata).join("npm"));
    }
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        let programs = Path::new(&local_appdata).join("Programs");
        search_dirs.push(programs.clone());
        search_dirs.push(programs.join("OpenAI").join("Codex").join("bin"));
    }
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        let home = Path::new(&userprofile);
        search_dirs.push(home.join(".local").join("bin"));
        search_dirs.push(home.join(".cargo").join("bin"));
    }
    search_dirs
}

fn has_cli_extension(name: &str) -> bool {
    CLI_EXTENSIONS
        .iter()
        .filter(|ext| !ext.is_empty())
        .any(|ext| {
            name.len() >= ext.len() && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
        })
}

fn resolve_command_in_dirs(trimmed: &str, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    let already_has_ext = has_cli_extension(trimmed);
    for dir in search_dirs {
        if already_has_ext {
            let candidate = dir.join(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
            continue;
        }

        for ext in CLI_EXTENSIONS {
            let candidate_name = if ext.is_empty() {
                trimmed.to_string()
            } else {
                format!("{}{}", trimmed, ext)
            };
            let candidate = dir.join(&candidate_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolve a Windows CLI/ACP binary or shim (`.exe`, `.cmd`, `.bat`) by checking
/// direct path, `PATH`, `%APPDATA%\npm`, `%LOCALAPPDATA%\Programs`,
/// `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin`, `%USERPROFILE%\.local\bin`,
/// `%USERPROFILE%\.cargo\bin`, and `where.exe`.
pub fn resolve_windows_command(bin: &str) -> Option<PathBuf> {
    let trimmed = bin.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }

    let direct = PathBuf::from(trimmed);
    if direct.is_file() {
        if direct.is_relative() {
            if let Ok(cwd) = std::env::current_dir() {
                return Some(cwd.join(&direct));
            }
        }
        return Some(direct);
    }

    let search_dirs = windows_search_dirs();
    if let Some(found) = resolve_command_in_dirs(trimmed, &search_dirs) {
        return Some(found);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(output) = std::process::Command::new("where.exe")
            .arg(trimmed)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let candidates: Vec<PathBuf> = stdout
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_file())
                    .collect();
                if let Some(preferred) = candidates
                    .iter()
                    .find(|p| has_cli_extension(&p.to_string_lossy()))
                {
                    return Some(preferred.clone());
                }
                if let Some(first) = candidates.into_iter().next() {
                    return Some(first);
                }
            }
        }
    }

    None
}

/// Detect installed CLI and ACP agents on this machine.
pub fn detect_installed_clis() -> Vec<(ProviderKind, bool, String)> {
    let probes = [
        (ProviderKind::ClaudeCli, "claude", "Claude Code"),
        (ProviderKind::CodexCli, "codex", "Codex CLI"),
        (ProviderKind::Acp, "opencode", "OpenCode"),
        (ProviderKind::Acp, "antigravity", "Antigravity"),
        (ProviderKind::Acp, "cursor", "Cursor"),
        (ProviderKind::Acp, "devin", "Devin"),
    ];

    probes
        .into_iter()
        .map(|(kind, bin, label)| match resolve_windows_command(bin) {
            Some(path) => (kind, true, format!("{}: {}", label, path.display())),
            None => (kind, false, format!("{}: not found", label)),
        })
        .collect()
}

/// Detect individual ACP-compatible agents (`opencode`, `antigravity`, `cursor`, `devin`).
pub fn detect_acp_agents() -> Vec<AcpAgentInfo> {
    let specs = [
        ("opencode", "OpenCode", "opencode", "opencode acp"),
        ("antigravity", "Antigravity", "antigravity", "antigravity"),
        ("cursor", "Cursor", "cursor", "cursor"),
        ("devin", "Devin", "devin", "devin"),
    ];

    specs
        .into_iter()
        .map(|(id, name, bin, command)| match resolve_windows_command(bin) {
            Some(path) => AcpAgentInfo {
                id: id.to_string(),
                name: name.to_string(),
                command: command.to_string(),
                detected: true,
                detail: format!("Detected at {}", path.display()),
            },
            None => AcpAgentInfo {
                id: id.to_string(),
                name: name.to_string(),
                command: command.to_string(),
                detected: false,
                detail: "Not found in PATH or standard Windows locations".to_string(),
            },
        })
        .collect()
}

fn first_non_empty_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn claude_home_dir() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("HOME").ok().filter(|s| !s.trim().is_empty()))
        .map(PathBuf::from)
}

fn claude_credentials_exist() -> bool {
    if let Some(home_path) = claude_home_dir() {
        if home_path.join(".claude").join(".credentials.json").is_file()
            || home_path.join(".claude.json").is_file()
        {
            return true;
        }
    }
    false
}

#[derive(Debug, Default)]
struct ClaudeSettingsInfo {
    local_proxy_url: Option<String>,
    local_proxy_host_port: Option<(String, u16)>,
    enabled_plugins: Vec<String>,
}

fn parse_local_http_host_port(raw_url: &str) -> Option<(String, u16)> {
    let trimmed = raw_url.trim();
    let rest = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        &trimmed[7..]
    } else if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
        &trimmed[8..]
    } else {
        return None;
    };

    let authority = rest.split(['/', '?', '#']).next()?.trim();
    let host_port = authority.rsplit('@').next()?.trim();
    let (host, port_str) = if let Some(stripped) = host_port.strip_prefix('[') {
        let end = stripped.find(']')?;
        let host = &stripped[..end];
        let after = stripped[end + 1..].trim();
        let port = after.strip_prefix(':')?;
        (host, port)
    } else {
        host_port.rsplit_once(':')?
    };

    let port: u16 = port_str.trim().parse().ok()?;
    let lower = host.trim().to_ascii_lowercase();
    if lower == "127.0.0.1" || lower == "localhost" || lower == "::1" {
        Some((lower, port))
    } else {
        None
    }
}

fn parse_claude_settings_value(val: &Value) -> ClaudeSettingsInfo {
    let local_proxy_url = val
        .get("env")
        .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let local_proxy_host_port = local_proxy_url
        .as_deref()
        .and_then(parse_local_http_host_port);

    let enabled_plugins = val
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| (v.as_bool() == Some(true)).then(|| k.clone()))
                .collect()
        })
        .unwrap_or_default();

    ClaudeSettingsInfo {
        local_proxy_url,
        local_proxy_host_port,
        enabled_plugins,
    }
}

fn load_claude_settings_info() -> ClaudeSettingsInfo {
    let Some(home) = claude_home_dir() else {
        return ClaudeSettingsInfo::default();
    };
    let settings_path = home.join(".claude").join("settings.json");
    let Ok(raw) = std::fs::read_to_string(settings_path) else {
        return ClaudeSettingsInfo::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return ClaudeSettingsInfo::default();
    };
    parse_claude_settings_value(&val)
}

fn build_claude_settings_override_json(settings: &ClaudeSettingsInfo) -> Result<String> {
    let mut disabled = serde_json::Map::new();
    disabled.insert(
        "superpowers@claude-plugins-official".to_string(),
        json!(false),
    );
    disabled.insert(
        "frontend-design@claude-plugins-official".to_string(),
        json!(false),
    );
    for plugin in &settings.enabled_plugins {
        disabled.insert(plugin.clone(), json!(false));
    }
    Ok(serde_json::to_string(&json!({
        "enabledPlugins": disabled
    }))?)
}

fn check_local_proxy_sync(host: &str, port: u16) -> bool {
    let timeout = Duration::from_millis(LOCAL_PROXY_CONNECT_TIMEOUT_MS);
    let addrs: Vec<SocketAddr> = match host {
        "127.0.0.1" => vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)],
        "::1" => vec![SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)],
        _ => vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
        ],
    };
    addrs
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
}

async fn check_local_proxy_reachable(settings: &ClaudeSettingsInfo) -> Result<()> {
    let (Some(url), Some((host, port))) = (
        settings.local_proxy_url.clone(),
        settings.local_proxy_host_port.clone(),
    ) else {
        return Ok(());
    };

    let reachable = tokio::task::spawn_blocking(move || check_local_proxy_sync(&host, port))
        .await
        .unwrap_or(false);

    if reachable {
        Ok(())
    } else {
        bail!(
            "Claude Code CLI is configured in ~/.claude/settings.json to use local proxy {}, which is not running. Start your proxy or remove ANTHROPIC_BASE_URL from ~/.claude/settings.json to use Claude OAuth directly.",
            url
        )
    }
}

fn format_claude_version_label(version_info: &str, exe: &Path) -> String {
    let trimmed = version_info.trim();
    if trimmed.is_empty() {
        return format!("Resolved {}", exe.display());
    }
    if trimmed.to_ascii_lowercase().contains("claude") {
        let ver_token = trimmed.split_whitespace().next().unwrap_or(trimmed);
        if ver_token
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
        {
            return format!("claude {}", ver_token);
        }
    }
    trimmed.to_string()
}

fn parse_claude_auth_status_json(raw: &str) -> Option<(bool, String)> {
    let val: Value = serde_json::from_str(raw.trim()).ok()?;
    let logged_in = val.get("loggedIn").and_then(Value::as_bool)?;
    let auth_method = val
        .get("authMethod")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    Some((logged_in, auth_method))
}

/// Verify that a CLI or ACP binary resolves on Windows, responds to `--version`,
/// and surfaces auth/login status without flashing a console window (`CREATE_NO_WINDOW`).
pub async fn test_cli_or_acp(kind: ProviderKind, custom_cmd: Option<&str>) -> Result<String> {
    let exe = match kind {
        ProviderKind::ClaudeCli => {
            let bin = custom_cmd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("claude");
            resolve_windows_command(bin).ok_or_else(|| {
                anyhow!(
                    "Claude CLI '{}' was not found in PATH, .local/bin, or npm shims",
                    bin
                )
            })?
        }
        ProviderKind::CodexCli => {
            let bin = custom_cmd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("codex");
            resolve_windows_command(bin).ok_or_else(|| {
                anyhow!(
                    "Codex CLI '{}' was not found in PATH, OpenAI Codex bin, or npm shims",
                    bin
                )
            })?
        }
        ProviderKind::Acp => {
            let (exe, _) = resolve_acp_command(custom_cmd)?;
            exe
        }
        _ => bail!("{} is not a CLI/ACP provider", kind.display_name()),
    };

    let version_args = vec!["--version".to_string()];
    let version_out = run_hidden_process(
        &exe,
        &version_args,
        None,
        None,
        &[],
        CLI_PROBE_TIMEOUT_SECS,
        "CLI --version probe timed out after 10s",
    )
    .await?;

    let version_info = first_non_empty_line(&version_out.stdout)
        .or_else(|| first_non_empty_line(&version_out.stderr))
        .unwrap_or_default();

    if !version_out.status.success() {
        bail!(
            "Binary '{}' exited with {:?}: {}",
            exe.display(),
            version_out.status.code(),
            version_info
        );
    }

    let ver_label = if version_info.is_empty() {
        format!("Resolved {}", exe.display())
    } else {
        version_info.clone()
    };

    match kind {
        ProviderKind::CodexCli => {
            let status_args = vec!["login".to_string(), "status".to_string()];
            let login_status = match run_hidden_process(
                &exe,
                &status_args,
                None,
                None,
                &[],
                CLI_PROBE_TIMEOUT_SECS,
                "Codex login status probe timed out after 10s",
            )
            .await
            {
                Ok(out) => {
                    let status_line = first_non_empty_line(&out.stdout)
                        .or_else(|| first_non_empty_line(&out.stderr));
                    if out.status.success() {
                        match status_line {
                            Some(line)
                                if line.to_ascii_lowercase().contains("not logged in") =>
                            {
                                "Not logged in — run codex login".to_string()
                            }
                            Some(line) => line,
                            None => "Logged in".to_string(),
                        }
                    } else {
                        "Not logged in — run codex login".to_string()
                    }
                }
                Err(_) => "Not logged in — run codex login".to_string(),
            };
            Ok(format!("{} — {}", ver_label, login_status))
        }
        ProviderKind::ClaudeCli => {
            let claude_ver_label = format_claude_version_label(&version_info, &exe);
            let auth_args = vec!["auth".to_string(), "status".to_string()];
            let auth_out = run_hidden_process(
                &exe,
                &auth_args,
                None,
                None,
                &[],
                CLI_PROBE_TIMEOUT_SECS,
                "Claude auth status probe timed out after 10s",
            )
            .await;

            let mut is_logged_in = false;
            let auth_part = match auth_out {
                Ok(out) => {
                    let parsed = parse_claude_auth_status_json(&out.stdout)
                        .or_else(|| parse_claude_auth_status_json(&out.stderr));
                    match parsed {
                        Some((true, method)) => {
                            is_logged_in = true;
                            format!("Logged in ({})", method)
                        }
                        Some((false, _)) => "Not logged in — run claude auth login".to_string(),
                        None if out.status.success() && claude_credentials_exist() => {
                            is_logged_in = true;
                            "Authenticated (credentials found)".to_string()
                        }
                        None => "Not logged in — run claude auth login".to_string(),
                    }
                }
                Err(_) if claude_credentials_exist() => {
                    is_logged_in = true;
                    "Authenticated (credentials found)".to_string()
                }
                Err(_)
                    if std::env::var("ANTHROPIC_API_KEY")
                        .map(|v| !v.trim().is_empty())
                        .unwrap_or(false) =>
                {
                    is_logged_in = true;
                    "Authenticated (ANTHROPIC_API_KEY)".to_string()
                }
                Err(_) => "Not logged in — run claude auth login".to_string(),
            };

            let settings_info = load_claude_settings_info();
            if settings_info.local_proxy_url.is_some() {
                match check_local_proxy_reachable(&settings_info).await {
                    Ok(()) => Ok(format!(
                        "{} — {}; Proxy reachable — ready",
                        claude_ver_label, auth_part
                    )),
                    Err(_) => {
                        let proxy_url = settings_info.local_proxy_url.as_deref().unwrap_or("");
                        Ok(format!(
                            "{} — {}; warning: local proxy {} offline",
                            claude_ver_label, auth_part, proxy_url
                        ))
                    }
                }
            } else if is_logged_in {
                Ok(format!("{} — {} — Ready", claude_ver_label, auth_part))
            } else {
                Ok(format!("{} — {}", claude_ver_label, auth_part))
            }
        }
        ProviderKind::Acp => {
            if version_info.is_empty() {
                Ok(format!("Resolved {}", exe.display()))
            } else {
                Ok(format!("{} ({})", version_info, exe.display()))
            }
        }
        _ => unreachable!(),
    }
}

fn build_hidden_command(exe: &Path, args: &[String]) -> Command {
    let is_batch_shim = exe
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);

    let mut cmd = if is_batch_shim {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(exe);
        for a in args {
            c.arg(a);
        }
        c
    } else {
        let mut c = Command::new(exe);
        for a in args {
            c.arg(a);
        }
        c
    };

    cmd.current_dir(std::env::temp_dir()).kill_on_drop(true);

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd
}

struct ProcessOutput {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

async fn run_hidden_process(
    exe: &Path,
    args: &[String],
    stdin_bytes: Option<&[u8]>,
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    timeout_secs: u64,
    timeout_msg: &str,
) -> Result<ProcessOutput> {
    let mut cmd = build_hidden_command(exe, args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.stdin(if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", exe.display()))?;

    let child_stdin = if stdin_bytes.is_some() {
        Some(
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("failed to open stdin for {}", exe.display()))?,
        )
    } else {
        None
    };
    let mut child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("failed to open stdout for {}", exe.display()))?;
    let mut child_stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("failed to open stderr for {}", exe.display()))?;

    let io_and_wait = async {
        let write_fut = async {
            if let (Some(mut stdin), Some(bytes)) = (child_stdin, stdin_bytes) {
                let res = match stdin.write_all(bytes).await {
                    Ok(()) => stdin.flush().await,
                    Err(err) => Err(err),
                };
                drop(stdin);
                match res {
                    Ok(()) => Ok(()),
                    Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                    Err(err) => {
                        Err(err).with_context(|| format!("failed to write stdin to {}", exe.display()))
                    }
                }
            } else {
                Ok(())
            }
        };

        let mut stdout_buf = Vec::new();
        let mut stderr_buf = Vec::new();
        let (write_res, stdout_res, stderr_res) = tokio::join!(
            write_fut,
            child_stdout.read_to_end(&mut stdout_buf),
            child_stderr.read_to_end(&mut stderr_buf),
        );

        stdout_res.with_context(|| format!("failed to read stdout from {}", exe.display()))?;
        stderr_res.with_context(|| format!("failed to read stderr from {}", exe.display()))?;

        let status = child
            .wait()
            .await
            .with_context(|| format!("failed to wait for {}", exe.display()))?;
        if status.success() {
            write_res?;
        }

        Ok::<ProcessOutput, anyhow::Error>(ProcessOutput {
            status,
            stdout: String::from_utf8_lossy(&stdout_buf).into_owned(),
            stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
        })
    };

    match tokio::time::timeout(Duration::from_secs(timeout_secs), io_and_wait).await {
        Ok(res) => res,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!("{}", timeout_msg);
        }
    }
}

struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn reserved(prefix: &str, ext: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{}_{}.{}", prefix, Uuid::new_v4(), ext));
        Self { path }
    }

    async fn from_base64_png(b64: &str) -> Result<Self> {
        let clean = clean_base64(Some(b64))
            .ok_or_else(|| anyhow!("base64 screenshot is empty"))?;
        let bytes = BASE64
            .decode(clean)
            .context("failed to decode base64 screenshot for CLI/ACP")?;
        let guard = Self::reserved("windive_shot", "png");
        tokio::fs::write(&guard.path, &bytes)
            .await
            .with_context(|| format!("failed to write temp screenshot {}", guard.path.display()))?;
        Ok(guard)
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    async fn create(prefix: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("{}_{}", prefix, Uuid::new_v4()));
        tokio::fs::create_dir_all(&path)
            .await
            .with_context(|| format!("failed to create temp dir {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn clean_base64(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if trimmed.starts_with("data:") {
        trimmed
            .split_once(";base64,")
            .map(|(_, data)| data.trim())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    if stripped.is_empty() {
        None
    } else {
        Some(stripped)
    }
}

fn build_claude_stream_json_input(prompt: &str, screenshot_base64: Option<&str>) -> Result<String> {
    let mut content = vec![json!({
        "type": "text",
        "text": prompt,
    })];
    if let Some(clean_b64) = clean_base64(screenshot_base64) {
        content.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": "image/png",
                "data": clean_b64,
            }
        }));
    }

    let msg = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": content,
        }
    });
    let mut line = serde_json::to_string(&msg)?;
    line.push('\n');
    Ok(line)
}

/// Build the full grounded prompt for CLI/ACP providers from a [`TurnRequest`],
/// forwarding window/browser context, image-mapped UI Automation elements,
/// recent conversation history, and previous action outcomes.
pub fn build_cli_acp_prompt(req: &TurnRequest) -> String {
    let system_prompt = build_decision_prompt(req);
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| req.provider.default_model());
    let has_shot = clean_base64(req.screenshot_base64.as_deref()).is_some();
    let vision_stripped = has_shot && !model_supports_vision(req.provider, model);

    let mut prompt = format!("{system_prompt}\n\nUser request:\n{}", req.prompt);
    if vision_stripped {
        prompt.push_str(&format!(
            "\n\n[Vision note: A desktop screenshot was captured, but model \"{}\" is text-only. Rely on the Context (Browser context, UI Automation elements, and Previous outcomes) above without inventing unseen visual details, and suggest switching to a vision-capable model if pixel inspection is required.]",
            model
        ));
    }
    prompt
}

/// Execute a [`TurnRequest`] via a local CLI (`claude -p`, `codex exec`) or ACP agent,
/// forwarding grounded screen/browser/UIA/history context and optional PNG screenshot.
pub async fn run_cli_or_acp_turn(req: &TurnRequest, custom_cmd: Option<&str>) -> Result<String> {
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| req.provider.default_model());
    let has_shot = clean_base64(req.screenshot_base64.as_deref()).is_some();
    let allow_vision = has_shot && model_supports_vision(req.provider, model);
    let combined_prompt = build_cli_acp_prompt(req);
    let screenshot = if allow_vision {
        req.screenshot_base64.as_deref()
    } else {
        None
    };

    run_cli_or_acp(req.provider, custom_cmd, &combined_prompt, screenshot).await
}

/// Execute a prompt via a local CLI (`claude -p`, `codex exec`) or ACP JSON-RPC stdio agent.
pub async fn run_cli_or_acp(
    kind: ProviderKind,
    custom_cmd: Option<&str>,
    prompt: &str,
    screenshot_base64: Option<&str>,
) -> Result<String> {
    let timeout_msg = format!("CLI provider timed out after {}s", CLI_ACP_TIMEOUT_SECS);

    match kind {
        ProviderKind::ClaudeCli => {
            let bin = custom_cmd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("claude");
            let exe = resolve_windows_command(bin).ok_or_else(|| {
                anyhow!(
                    "Claude CLI '{}' was not found in PATH, .local/bin, or npm shims",
                    bin
                )
            })?;

            let settings_info = load_claude_settings_info();
            check_local_proxy_reachable(&settings_info).await?;

            let isolated_dir = TempDirGuard::create("windive_claude").await?;
            let settings_override = TempFileGuard::reserved("windive_claude_settings", "json");
            let override_json = build_claude_settings_override_json(&settings_info)?;
            tokio::fs::write(&settings_override.path, override_json)
                .await
                .with_context(|| {
                    format!(
                        "failed to write temp Claude settings override {}",
                        settings_override.path.display()
                    )
                })?;

            let args = vec![
                "-p".to_string(),
                "--input-format".to_string(),
                "stream-json".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--verbose".to_string(),
                "--no-session-persistence".to_string(),
                "--tools".to_string(),
                String::new(),
                "--strict-mcp-config".to_string(),
                "--effort".to_string(),
                "low".to_string(),
                "--disable-slash-commands".to_string(),
                "--settings".to_string(),
                settings_override.path.to_string_lossy().to_string(),
            ];
            let stdin_line = build_claude_stream_json_input(prompt, screenshot_base64)?;
            let output = run_hidden_process(
                &exe,
                &args,
                Some(stdin_line.as_bytes()),
                Some(&isolated_dir.path),
                &[("CLAUDE_CODE_MAX_RETRIES", "1")],
                CLI_ACP_TIMEOUT_SECS,
                &timeout_msg,
            )
            .await?;

            if !output.status.success() {
                bail!("{}", format_cli_failure("Claude CLI", &exe, &output));
            }

            extract_claude_output(&output.stdout)
        }
        ProviderKind::CodexCli => {
            let bin = custom_cmd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("codex");
            let exe = resolve_windows_command(bin).ok_or_else(|| {
                anyhow!(
                    "Codex CLI '{}' was not found in PATH, OpenAI Codex bin, or npm shims",
                    bin
                )
            })?;
            let _temp_shot = match clean_base64(screenshot_base64) {
                Some(b64) => Some(TempFileGuard::from_base64_png(b64).await?),
                None => None,
            };
            let isolated_dir = TempDirGuard::create("windive_codex").await?;
            let temp_out = TempFileGuard::reserved("windive_codex_out", "txt");

            let mut args = vec![
                "exec".to_string(),
                "--skip-git-repo-check".to_string(),
                "--ephemeral".to_string(),
                "--ignore-user-config".to_string(),
                "--sandbox".to_string(),
                "read-only".to_string(),
                "--color".to_string(),
                "never".to_string(),
                "-c".to_string(),
                "model_reasoning_effort=\"low\"".to_string(),
                "-C".to_string(),
                isolated_dir.path.to_string_lossy().to_string(),
                "--json".to_string(),
                "-o".to_string(),
                temp_out.path.to_string_lossy().to_string(),
            ];
            if let Some(shot) = &_temp_shot {
                args.push("-i".to_string());
                args.push(shot.path.to_string_lossy().to_string());
            }
            args.push("-".to_string());

            let output = run_hidden_process(
                &exe,
                &args,
                Some(prompt.as_bytes()),
                Some(&isolated_dir.path),
                &[],
                CLI_ACP_TIMEOUT_SECS,
                &timeout_msg,
            )
            .await?;

            if !output.status.success() {
                bail!("{}", format_cli_failure("Codex CLI", &exe, &output));
            }

            if let Ok(file_out) = tokio::fs::read_to_string(&temp_out.path).await {
                let trimmed = file_out.trim();
                if !trimmed.is_empty() {
                    return Ok(trimmed.to_string());
                }
            }

            extract_codex_jsonl_output(&output.stdout)
        }
        ProviderKind::Acp => {
            let _temp_shot = match clean_base64(screenshot_base64) {
                Some(b64) => Some(TempFileGuard::from_base64_png(b64).await?),
                None => None,
            };
            let full_prompt = match &_temp_shot {
                Some(shot) => format!(
                    "{}\n\n[Attached desktop screenshot PNG: {}]",
                    prompt,
                    shot.path.display()
                ),
                None => prompt.to_string(),
            };

            let (exe, extra_args) = resolve_acp_command(custom_cmd)?;
            match run_acp_stdio(&exe, &extra_args, &full_prompt).await {
                Ok(out) if !out.trim().is_empty() => Ok(out),
                acp_err => {
                    // Graceful fallback if the binary expects direct CLI flags rather than ACP stdio.
                    let mut fallback_args = extra_args
                        .into_iter()
                        .filter(|a| a != "acp")
                        .collect::<Vec<_>>();
                    fallback_args.push(full_prompt);
                    match run_oneshot_cli(&exe, &fallback_args).await {
                        Ok(out) => Ok(out),
                        Err(_) => acp_err,
                    }
                }
            }
        }
        _ => bail!("{} is not a CLI/ACP provider", kind.display_name()),
    }
}

async fn run_oneshot_cli(exe: &Path, args: &[String]) -> Result<String> {
    let output = run_hidden_process(
        exe,
        args,
        None,
        None,
        &[],
        CLI_ACP_TIMEOUT_SECS,
        &format!("CLI provider timed out after {}s", CLI_ACP_TIMEOUT_SECS),
    )
    .await?;

    if !output.status.success() {
        bail!("{}", format_cli_failure("CLI", exe, &output));
    }

    let stdout = output.stdout.trim().to_string();
    if stdout.is_empty() {
        bail!("CLI '{}' returned empty output", exe.display());
    }
    Ok(stdout)
}

fn resolve_acp_command(custom_cmd: Option<&str>) -> Result<(PathBuf, Vec<String>)> {
    if let Some(raw) = custom_cmd.map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<String> = raw.split_whitespace().map(str::to_string).collect();
        let bin = &parts[0];
        let exe = resolve_windows_command(bin)
            .ok_or_else(|| anyhow!("Custom ACP command '{}' not found", bin))?;
        return Ok((exe, parts[1..].to_vec()));
    }

    for (bin, args) in [
        ("opencode", vec!["acp".to_string()]),
        ("antigravity", vec!["acp".to_string()]),
        ("cursor", vec!["acp".to_string()]),
        ("devin", vec!["acp".to_string()]),
    ] {
        if let Some(exe) = resolve_windows_command(bin) {
            return Ok((exe, args));
        }
    }

    bail!("No ACP-compatible agent found (checked opencode, antigravity, cursor, devin)")
}

async fn run_acp_stdio(exe: &Path, args: &[String], prompt: &str) -> Result<String> {
    let mut cmd = build_hidden_command(exe, args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn ACP process {}", exe.display()))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("failed to open ACP stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("failed to open ACP stdout"))?;
    let mut reader = BufReader::new(stdout).lines();

    let result = tokio::time::timeout(Duration::from_secs(CLI_ACP_TIMEOUT_SECS), async {
        send_rpc(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": 1,
                    "clientCapabilities": {},
                    "clientInfo": { "name": "WinDive", "version": "0.1.0" }
                }
            }),
        )
        .await?;
        let _init_resp = wait_rpc_response(&mut reader, 1, None).await?;

        let cwd = std::env::temp_dir().to_string_lossy().to_string();

        send_rpc(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "session/new",
                "params": { "cwd": cwd, "mcpServers": [] }
            }),
        )
        .await?;
        let session_resp = wait_rpc_response(&mut reader, 2, None).await?;
        let session_id = session_resp
            .get("result")
            .and_then(|r| r.get("sessionId"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("ACP session/new response missing sessionId"))?
            .to_string();

        send_rpc(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": prompt }]
                }
            }),
        )
        .await?;

        let mut collected = String::new();
        let prompt_resp = wait_rpc_response(&mut reader, 3, Some(&mut collected)).await?;
        if collected.trim().is_empty() {
            if let Some(text) = prompt_resp
                .get("result")
                .and_then(|r| r.get("output"))
                .and_then(Value::as_str)
            {
                collected = text.to_string();
            }
        }
        Ok::<String, anyhow::Error>(collected.trim().to_string())
    })
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;

    result.with_context(|| format!("ACP stdio session timed out after {}s", CLI_ACP_TIMEOUT_SECS))?
}

fn extract_error_from_json_value(val: &Value) -> Option<String> {
    let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
    if event_type == "result" && val.get("is_error").and_then(Value::as_bool) == Some(true) {
        return extract_claude_result_error(val);
    }
    if event_type == "error" {
        if let Some(msg) = val
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| {
                val.get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .and_then(Value::as_str)
            })
        {
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    if event_type == "turn.failed" {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
            .or_else(|| val.get("message").and_then(Value::as_str))
        {
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    if event_type == "item.completed" {
        if let Some(item) = val.get("item") {
            if item.get("type").and_then(Value::as_str) == Some("error") {
                if let Some(msg) = item
                    .get("message")
                    .or_else(|| item.get("text"))
                    .and_then(Value::as_str)
                {
                    let trimmed = msg.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    if let Some(err) = val.get("error") {
        if let Some(msg) = err.get("message").or(Some(err)).and_then(Value::as_str) {
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_claude_result_error(val: &Value) -> Option<String> {
    if let Some(res) = val.get("result").and_then(Value::as_str) {
        let trimmed = res.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(err) = val
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(Value::as_str)
    {
        let trimmed = err.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(errors) = val.get("errors").and_then(Value::as_array) {
        let joined: Vec<&str> = errors
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("; "));
        }
    }
    if let Some(subtype) = val.get("subtype").and_then(Value::as_str) {
        let trimmed = subtype.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn extract_text_from_content_value(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Value::Array(blocks) => {
            let mut parts = Vec::new();
            for block in blocks {
                let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                if block_type.is_empty()
                    || block_type == "text"
                    || block_type == "output_text"
                {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        let t = text.trim();
                        if !t.is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        _ => None,
    }
}

fn extract_claude_output(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Claude CLI returned empty output");
    }

    let mut final_result: Option<String> = None;
    let mut assistant_texts: Vec<String> = Vec::new();
    let mut last_error: Option<String> = None;
    let mut saw_json = false;
    let mut non_json_lines: Vec<String> = Vec::new();

    for line in trimmed.lines() {
        let line_trimmed = line.trim();
        if line_trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(line_trimmed) else {
            non_json_lines.push(line_trimmed.to_string());
            continue;
        };
        saw_json = true;

        match val.get("type").and_then(Value::as_str) {
            Some("result") => {
                if val.get("is_error").and_then(Value::as_bool) == Some(true) {
                    let err_text = extract_claude_result_error(&val)
                        .unwrap_or_else(|| "Claude CLI returned an error result".to_string());
                    bail!("Claude CLI error: {}", err_text);
                }
                if let Some(res) = val.get("result").and_then(Value::as_str) {
                    let res_trimmed = res.trim();
                    if !res_trimmed.is_empty() {
                        final_result = Some(res_trimmed.to_string());
                    }
                }
            }
            Some("assistant") => {
                if let Some(content) = val
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .or_else(|| val.get("content"))
                {
                    if let Some(text) = extract_text_from_content_value(content) {
                        assistant_texts.push(text);
                    }
                }
                if let Some(err) = extract_error_from_json_value(&val) {
                    last_error = Some(err);
                }
            }
            Some("error") => {
                if let Some(err) = extract_error_from_json_value(&val) {
                    last_error = Some(err);
                }
            }
            _ => {
                if let Some(res) = val.get("result").and_then(Value::as_str) {
                    let res_trimmed = res.trim();
                    if !res_trimmed.is_empty() {
                        final_result = Some(res_trimmed.to_string());
                    }
                } else if let Some(err) = extract_error_from_json_value(&val) {
                    last_error = Some(err);
                }
            }
        }
    }

    if let Some(res) = final_result {
        return Ok(res);
    }
    if !assistant_texts.is_empty() {
        return Ok(assistant_texts.join("\n").trim().to_string());
    }
    if let Some(err) = last_error {
        bail!("Claude CLI error: {}", err);
    }
    if !saw_json {
        return Ok(trimmed.to_string());
    }
    if !non_json_lines.is_empty() {
        return Ok(non_json_lines.join("\n"));
    }

    bail!("Claude CLI returned empty output")
}

fn extract_agent_message_value(agent_msg: &Value) -> Option<String> {
    if let Some(s) = agent_msg.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(s) = agent_msg
        .get("text")
        .or_else(|| agent_msg.get("message"))
        .and_then(Value::as_str)
    {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(content) = agent_msg.get("content") {
        return extract_text_from_content_value(content);
    }
    None
}

fn extract_codex_item_text(item: &Value) -> Option<String> {
    let item_type = item.get("type").and_then(Value::as_str);
    match item_type {
        Some("agent_message") | Some("message") | None => {}
        _ => return None,
    }

    if let Some(text) = item
        .get("text")
        .or_else(|| item.get("message"))
        .and_then(Value::as_str)
    {
        let t = text.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }

    if let Some(content) = item.get("content") {
        if let Some(text) = extract_text_from_content_value(content) {
            return Some(text);
        }
    }

    item.get("agent_message")
        .and_then(extract_agent_message_value)
}

fn extract_codex_jsonl_output(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Codex CLI returned empty output");
    }

    let mut completed_messages: Vec<String> = Vec::new();
    let mut fallback_messages: Vec<String> = Vec::new();
    let mut last_error: Option<String> = None;
    let mut saw_json = false;
    let mut non_json_lines: Vec<String> = Vec::new();

    for line in trimmed.lines() {
        let line_trimmed = line.trim();
        if line_trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(line_trimmed) else {
            non_json_lines.push(line_trimmed.to_string());
            continue;
        };
        saw_json = true;

        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "item.completed" => {
                if let Some(item) = val.get("item") {
                    if let Some(msg) = extract_codex_item_text(item) {
                        completed_messages.push(msg);
                    } else if let Some(err) = extract_error_from_json_value(&val) {
                        last_error = Some(err);
                    }
                } else if let Some(msg) = val
                    .get("agent_message")
                    .and_then(extract_agent_message_value)
                    .or_else(|| {
                        val.get("message")
                            .or_else(|| val.get("text"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
                {
                    completed_messages.push(msg);
                }
            }
            "error" | "turn.failed" => {
                if let Some(err) = extract_error_from_json_value(&val) {
                    last_error = Some(err);
                }
            }
            "thread.started" | "turn.started" | "turn.completed" | "item.started"
            | "item.updated" => {}
            _ => {
                if let Some(msg) = val
                    .get("agent_message")
                    .and_then(extract_agent_message_value)
                {
                    fallback_messages.push(msg);
                    continue;
                }
                if let Some(msg) = val
                    .get("result")
                    .or_else(|| val.get("output"))
                    .or_else(|| val.get("message"))
                    .or_else(|| val.get("text"))
                    .and_then(Value::as_str)
                {
                    let t = msg.trim();
                    if !t.is_empty() {
                        fallback_messages.push(t.to_string());
                    }
                } else if let Some(err) = extract_error_from_json_value(&val) {
                    last_error = Some(err);
                }
            }
        }
    }

    if let Some(last) = completed_messages.pop() {
        return Ok(last);
    }
    if let Some(last) = fallback_messages.pop() {
        return Ok(last);
    }
    if let Some(err) = last_error {
        bail!("Codex CLI error: {}", err);
    }
    if !saw_json {
        return Ok(trimmed.to_string());
    }
    if !non_json_lines.is_empty() {
        return Ok(non_json_lines.join("\n"));
    }

    bail!("Codex CLI returned empty output")
}

fn format_cli_failure(label: &str, exe: &Path, output: &ProcessOutput) -> String {
    let mut json_errors: Vec<String> = Vec::new();
    for line in output.stdout.lines().chain(output.stderr.lines()) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(err) = extract_error_from_json_value(&val) {
                if !json_errors.contains(&err) {
                    json_errors.push(err);
                }
            }
        }
    }

    let stderr_clean = output.stderr.trim();
    let stdout_clean = output.stdout.trim();
    let detail = if !json_errors.is_empty() {
        let joined = json_errors.join(" | ");
        if !stderr_clean.is_empty() && !joined.contains(stderr_clean) {
            format!("{} ({})", joined, stderr_clean)
        } else {
            joined
        }
    } else if !stderr_clean.is_empty() {
        stderr_clean.to_string()
    } else if !stdout_clean.is_empty() {
        stdout_clean.to_string()
    } else {
        "no error details".to_string()
    };

    let snippet: String = detail.chars().take(400).collect();
    format!(
        "{} '{}' failed with status {:?}: {}",
        label,
        exe.display(),
        output.status.code(),
        snippet
    )
}

async fn send_rpc(stdin: &mut tokio::process::ChildStdin, msg: Value) -> Result<()> {
    let mut line = serde_json::to_string(&msg)?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

async fn wait_rpc_response(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: i64,
    mut collected_text: Option<&mut String>,
) -> Result<Value> {
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if val.get("id").and_then(Value::as_i64) == Some(expected_id) {
            if let Some(err) = val.get("error") {
                bail!("ACP JSON-RPC error: {}", err);
            }
            return Ok(val);
        }

        if val.get("method").and_then(Value::as_str) == Some("session/update") {
            if let Some(buf) = collected_text.as_deref_mut() {
                if let Some(update) = val.get("params").and_then(|p| p.get("update")) {
                    let kind = update
                        .get("sessionUpdate")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if kind == "agent_message_chunk" {
                        if let Some(chunk) = update
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                        {
                            buf.push_str(chunk);
                        }
                    }
                }
            }
        }
    }

    bail!(
        "ACP process closed stdout before responding to id {}",
        expected_id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_clis_returns_all_six_entries() {
        let list = detect_installed_clis();
        assert_eq!(list.len(), 6);
    }

    #[test]
    fn resolve_cmd_handles_empty_input() {
        assert!(resolve_windows_command("").is_none());
        assert!(resolve_windows_command("   ").is_none());
    }

    #[test]
    fn detect_acp_agents_returns_four_entries() {
        let agents = detect_acp_agents();
        assert_eq!(agents.len(), 4);
        assert_eq!(agents[0].id, "opencode");
        assert_eq!(agents[0].command, "opencode acp");
        assert_eq!(agents[1].id, "antigravity");
        assert_eq!(agents[2].id, "cursor");
        assert_eq!(agents[3].id, "devin");
    }

    #[test]
    fn resolve_cmd_finds_windows_cmd_exe() {
        if cfg!(windows) {
            let resolved = resolve_windows_command("cmd").expect("cmd should resolve");
            assert!(resolved.is_file());
            let resolved_ext =
                resolve_windows_command("cmd.exe").expect("cmd.exe should resolve");
            assert!(resolved_ext.is_file());
            let resolved_upper =
                resolve_windows_command("CMD.EXE").expect("CMD.EXE should resolve");
            assert!(resolved_upper.is_file());
        }
    }

    #[test]
    fn resolve_command_in_dirs_prefers_exe_and_cmd_over_extensionless_shim() {
        let dir = std::env::temp_dir().join(format!("windive_resolve_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("mycli");
        let cmd_file = dir.join("mycli.cmd");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();
        std::fs::write(&cmd_file, "@echo off\r\n").unwrap();

        let found = resolve_command_in_dirs("mycli", std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);

        if cfg!(windows) {
            assert_eq!(found, Some(cmd_file));
        } else {
            assert_eq!(found, Some(shim));
        }
    }

    #[test]
    fn windows_search_dirs_includes_openai_codex_bin() {
        if cfg!(windows) && std::env::var("LOCALAPPDATA").is_ok() {
            let dirs = windows_search_dirs();
            assert!(dirs.iter().any(|p| {
                let s = p.to_string_lossy().to_ascii_lowercase();
                s.ends_with("programs\\openai\\codex\\bin")
            }));
        }
    }

    #[test]
    fn extracts_claude_stream_json_result_and_errors() {
        let stream = concat!(
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            "\n",
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"draft"}]}}"#,
            "\n",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"{\"message\":\"ok\",\"actions\":[]}"}"#,
            "\n"
        );
        assert_eq!(
            extract_claude_output(stream).unwrap(),
            r#"{"message":"ok","actions":[]}"#
        );

        let err_stream = concat!(
            r#"{"type":"system","subtype":"init"}"#,
            "\n",
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Authentication expired"}"#,
            "\n"
        );
        let err = extract_claude_output(err_stream).unwrap_err();
        assert!(err.to_string().contains("Authentication expired"));

        let assistant_only = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"fallback text"}]}}"#;
        assert_eq!(
            extract_claude_output(assistant_only).unwrap(),
            "fallback text"
        );

        assert_eq!(extract_claude_output("plain text").unwrap(), "plain text");
    }

    #[test]
    fn builds_claude_stream_json_user_message_with_optional_image() {
        let text_only = build_claude_stream_json_input("hello world", None).unwrap();
        assert!(text_only.ends_with('\n'));
        assert_eq!(text_only.lines().count(), 1);
        let parsed: Value = serde_json::from_str(text_only.trim()).unwrap();
        assert_eq!(parsed["type"], "user");
        assert_eq!(parsed["message"]["role"], "user");
        let content = parsed["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "hello world");

        let with_img = build_claude_stream_json_input(
            "click button",
            Some("data:image/png;base64,iVBORw0KGgo="),
        )
        .unwrap();
        let parsed_img: Value = serde_json::from_str(with_img.trim()).unwrap();
        let img_content = parsed_img["message"]["content"].as_array().unwrap();
        assert_eq!(img_content.len(), 2);
        assert_eq!(img_content[1]["type"], "image");
        assert_eq!(img_content[1]["source"]["type"], "base64");
        assert_eq!(img_content[1]["source"]["media_type"], "image/png");
        assert_eq!(img_content[1]["source"]["data"], "iVBORw0KGgo=");
    }

    #[test]
    fn extracts_codex_jsonl_item_completed_agent_message() {
        let jsonl = concat!(
            r#"{"type":"thread.started","thread_id":"t_1"}"#,
            "\n",
            r#"{"type":"turn.started"}"#,
            "\n",
            r#"{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"checking screen"}}"#,
            "\n",
            r#"{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"{\"message\":\"clicked\",\"actions\":[]}"}}"#,
            "\n",
            r#"{"type":"turn.completed","usage":{"input_tokens":10}}"#,
            "\n"
        );
        assert_eq!(
            extract_codex_jsonl_output(jsonl).unwrap(),
            r#"{"message":"clicked","actions":[]}"#
        );

        let direct_fields =
            r#"{"type":"item.completed","agent_message":{"text":"direct agent msg"}}"#;
        assert_eq!(
            extract_codex_jsonl_output(direct_fields).unwrap(),
            "direct agent msg"
        );

        assert_eq!(
            extract_codex_jsonl_output(r#"{"output":"done"}"#).unwrap(),
            "done"
        );
    }

    #[test]
    fn formats_codex_and_claude_json_errors_on_failure() {
        let output = ProcessOutput {
            status: {
                #[cfg(windows)]
                {
                    use std::os::windows::process::ExitStatusExt;
                    std::process::ExitStatus::from_raw(1)
                }
                #[cfg(not(windows))]
                {
                    use std::os::unix::process::ExitStatusExt;
                    std::process::ExitStatus::from_raw(256)
                }
            },
            stdout: concat!(
                r#"{"type":"error","message":"Not logged in"}"#,
                "\n",
                r#"{"type":"turn.failed","error":{"message":"Run codex login"}}"#,
                "\n"
            )
            .to_string(),
            stderr: "Reading prompt from stdin...".to_string(),
        };

        let msg = format_cli_failure("Codex CLI", Path::new("codex.exe"), &output);
        assert!(msg.contains("Not logged in"));
        assert!(msg.contains("Run codex login"));
    }

    #[test]
    fn temp_file_guard_removes_file_on_drop() {
        let path = {
            let guard = TempFileGuard::reserved("windive_guard_test", "txt");
            std::fs::write(&guard.path, "temp").unwrap();
            assert!(guard.path.is_file());
            guard.path.clone()
        };
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn temp_dir_guard_removes_directory_on_drop() {
        let dir_path = {
            let guard = TempDirGuard::create("windive_dir_test").await.unwrap();
            assert!(guard.path.is_dir());
            std::fs::write(guard.path.join("nested.txt"), "ok").unwrap();
            guard.path.clone()
        };
        assert!(!dir_path.exists());
    }

    #[test]
    fn parses_claude_settings_local_proxy_and_plugins() {
        assert_eq!(
            parse_local_http_host_port("http://127.0.0.1:31415"),
            Some(("127.0.0.1".to_string(), 31415))
        );
        assert_eq!(
            parse_local_http_host_port("http://localhost:8080/v1"),
            Some(("localhost".to_string(), 8080))
        );
        assert_eq!(parse_local_http_host_port("https://api.anthropic.com"), None);
        assert_eq!(parse_local_http_host_port("http://192.168.1.50:31415"), None);

        let settings_val = json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:31415"
            },
            "enabledPlugins": {
                "superpowers@claude-plugins-official": true,
                "custom-plugin@org": true,
                "already-off@org": false
            }
        });
        let info = parse_claude_settings_value(&settings_val);
        assert_eq!(
            info.local_proxy_url.as_deref(),
            Some("http://127.0.0.1:31415")
        );
        assert_eq!(
            info.local_proxy_host_port,
            Some(("127.0.0.1".to_string(), 31415))
        );
        assert!(info
            .enabled_plugins
            .contains(&"superpowers@claude-plugins-official".to_string()));
        assert!(info.enabled_plugins.contains(&"custom-plugin@org".to_string()));
        assert!(!info.enabled_plugins.contains(&"already-off@org".to_string()));

        let override_json: Value =
            serde_json::from_str(&build_claude_settings_override_json(&info).unwrap()).unwrap();
        assert_eq!(
            override_json["enabledPlugins"]["superpowers@claude-plugins-official"],
            false
        );
        assert_eq!(
            override_json["enabledPlugins"]["frontend-design@claude-plugins-official"],
            false
        );
        assert_eq!(override_json["enabledPlugins"]["custom-plugin@org"], false);
    }

    #[test]
    fn parses_claude_auth_status_json_output() {
        let logged_in = r#"{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty"}"#;
        assert_eq!(
            parse_claude_auth_status_json(logged_in),
            Some((true, "oauth_token".to_string()))
        );

        let logged_out = r#"{"loggedIn":false}"#;
        assert_eq!(
            parse_claude_auth_status_json(logged_out),
            Some((false, "unknown".to_string()))
        );
    }

    #[tokio::test]
    async fn preflight_proxy_check_detects_offline_and_online_local_ports() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let live_port = listener.local_addr().unwrap().port();
        let live_info = ClaudeSettingsInfo {
            local_proxy_url: Some(format!("http://127.0.0.1:{}", live_port)),
            local_proxy_host_port: Some(("127.0.0.1".to_string(), live_port)),
            enabled_plugins: Vec::new(),
        };
        assert!(check_local_proxy_reachable(&live_info).await.is_ok());

        drop(listener);
        let err = check_local_proxy_reachable(&live_info).await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("is not running"));
        assert!(msg.contains("ANTHROPIC_BASE_URL"));
    }

    #[test]
    fn cli_acp_prompt_forwards_browser_image_mapped_uia_history_and_outcomes() {
        use windive_core::{ActionOutcome, BrowserContext, MemoryEntry, UiElementInfo};

        let req = TurnRequest {
            prompt: "What happened and which button should I click?".to_string(),
            provider: ProviderKind::ClaudeCli,
            model: Some("sonnet".to_string()),
            share_screen: true,
            screenshot_base64: Some("iVBORw0KGgo=".to_string()),
            active_window_title: Some("Docs - Chrome".to_string()),
            active_process: Some("chrome.exe".to_string()),
            screen_x: Some(-1920),
            screen_y: Some(0),
            screen_width: Some(3840),
            screen_height: Some(1080),
            image_width: Some(1600),
            image_height: Some(450),
            browser_context: Some(BrowserContext {
                is_browser: true,
                browser_name: Some("Google Chrome".to_string()),
                page_title: Some("WinDive Docs".to_string()),
                url: Some("https://example.com/docs".to_string()),
                interactive_count: 8,
            }),
            ui_elements: vec![
                UiElementInfo {
                    index: 0,
                    control_type: "Button".to_string(),
                    name: "Continue".to_string(),
                    is_password: false,
                    enabled: true,
                    in_web_content: true,
                    actions: vec!["invoke".to_string()],
                    cx: -960,
                    cy: 540,
                    x: -1000,
                    y: 520,
                    width: 80,
                    height: 40,
                    ..Default::default()
                },
                UiElementInfo {
                    index: 1,
                    control_type: "Edit".to_string(),
                    name: "Password".to_string(),
                    value_redacted: Some("secret-pw".to_string()),
                    is_password: true,
                    enabled: true,
                    ..Default::default()
                },
            ],
            conversation_history: vec![MemoryEntry {
                id: "m1".to_string(),
                timestamp: "2026-12-16T17:10:00Z".to_string(),
                prompt: "Open docs".to_string(),
                response: "Opened Chrome docs page.".to_string(),
                provider: "Claude Code CLI".to_string(),
            }],
            previous_outcomes: vec![ActionOutcome {
                action_label: "FocusWindow chrome.exe".to_string(),
                succeeded: true,
                detail: "Focused".to_string(),
            }],
            ..Default::default()
        };

        let prompt = build_cli_acp_prompt(&req);
        assert!(prompt.contains("Google Chrome"));
        assert!(prompt.contains("https://example.com/docs"));
        assert!(prompt.contains("Continue"));
        assert!(prompt.contains("@(400, 225)"));
        assert!(prompt.contains("[password]"));
        assert!(!prompt.contains("secret-pw"));
        assert!(prompt.contains("Open docs"));
        assert!(prompt.contains("Opened Chrome docs page."));
        assert!(prompt.contains("FocusWindow chrome.exe"));
        assert!(prompt.contains("User request:\nWhat happened and which button should I click?"));
    }
}
