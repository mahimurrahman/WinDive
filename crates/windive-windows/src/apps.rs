use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct InstalledApps;

impl InstalledApps {
    /// Scans `%ProgramData%\Microsoft\Windows\Start Menu\Programs` and
    /// `%APPDATA%\Microsoft\Windows\Start Menu\Programs` recursively for `.lnk` files.
    /// Returns `(app_name, full_lnk_path)` sorted case-insensitively by name.
    pub fn scan_start_menu_apps() -> Vec<(String, String)> {
        let mut roots = Vec::new();
        if let Ok(program_data) = std::env::var("ProgramData") {
            roots.push(
                PathBuf::from(program_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        if let Ok(app_data) = std::env::var("APPDATA") {
            roots.push(
                PathBuf::from(app_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }

        let mut results = Vec::new();
        for root in roots {
            if root.is_dir() {
                collect_lnk_files(&root, &mut results);
            }
        }

        results.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
        results
    }

    /// Launches an application by matching a `.lnk` in the Start Menu (case-insensitive substring)
    /// or launching `name_or_path` directly via `cmd /C start "" <target>`.
    pub fn launch_app(name_or_path: &str) -> Result<String> {
        let query = name_or_path.trim();
        if query.is_empty() {
            bail!("Application name or path cannot be empty");
        }

        let apps = Self::scan_start_menu_apps();
        let target = match query.to_ascii_lowercase().as_str() {
            "settings" | "windows settings" | "system settings" => "ms-settings:".to_string(),
            _ => find_matching_app(query, &apps).unwrap_or_else(|| query.to_string()),
        };

        Command::new("cmd")
            .args(["/C", "start", "", &target])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("Failed to launch application: {target}"))?;

        Ok(target)
    }

    /// Opens a URL in the default browser via `cmd /C start "" <url>`.
    pub fn open_url(url: &str) -> Result<()> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            bail!("URL cannot be empty");
        }

        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("Failed to open URL: {trimmed}"))?;

        Ok(())
    }
}

fn collect_lnk_files(dir: &Path, out: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                out.push((stem.to_string(), path.to_string_lossy().into_owned()));
            }
        }
    }
}

fn find_matching_app(query: &str, apps: &[(String, String)]) -> Option<String> {
    let q = query.to_ascii_lowercase();
    // Prefer exact name match, then prefix match, then substring match.
    if let Some((_, path)) = apps.iter().find(|(name, _)| name.to_ascii_lowercase() == q) {
        return Some(path.clone());
    }
    if let Some((_, path)) = apps
        .iter()
        .find(|(name, _)| name.to_ascii_lowercase().starts_with(&q))
    {
        return Some(path.clone());
    }
    apps.iter()
        .find(|(name, _)| name.to_ascii_lowercase().contains(&q))
        .map(|(_, path)| path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matching_app_prefers_exact_then_prefix_then_substring() {
        let apps = vec![
            ("Visual Studio Code".into(), r"C:\Apps\VSCode.lnk".into()),
            ("Code".into(), r"C:\Apps\Code.lnk".into()),
            ("Notepad++".into(), r"C:\Apps\NotepadPP.lnk".into()),
        ];
        assert_eq!(
            find_matching_app("code", &apps).as_deref(),
            Some(r"C:\Apps\Code.lnk")
        );
        assert_eq!(
            find_matching_app("studio", &apps).as_deref(),
            Some(r"C:\Apps\VSCode.lnk")
        );
        assert_eq!(find_matching_app("missing", &apps), None);
    }

    #[test]
    fn launch_app_and_open_url_reject_empty_input() {
        assert!(InstalledApps::launch_app("   ").is_err());
        assert!(InstalledApps::open_url("").is_err());
    }
}
