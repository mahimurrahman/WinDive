use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::models::{ProviderKind, SttMode};

/// Resolve the WinDive data directory, honoring a non-empty `WINDIVE_DATA_DIR` override
/// before falling back to `%LOCALAPPDATA%\WinDive\` (or `%USERPROFILE%\AppData\Local\WinDive`).
pub fn windive_data_dir() -> Result<PathBuf> {
    if let Some(override_dir) = std::env::var_os("WINDIVE_DATA_DIR") {
        let trimmed = override_dir.to_string_lossy();
        if !trimmed.trim().is_empty() {
            return Ok(PathBuf::from(trimmed.trim()));
        }
    }

    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|v| !v.to_string_lossy().trim().is_empty())
                .map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })
        .context("neither WINDIVE_DATA_DIR, LOCALAPPDATA, nor USERPROFILE environment variable is set")?;

    Ok(base.join("WinDive"))
}

/// Returns `true` when `model` for `kind` accepts multimodal image/vision inputs.
pub fn model_supports_vision(kind: ProviderKind, model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        return false;
    }
    match kind {
        ProviderKind::Anthropic | ProviderKind::Gemini => true,
        ProviderKind::OpenAi => {
            m.contains("gpt-6")
                || m.contains("gpt-5")
                || m.contains("gpt-4o")
                || m.contains("gpt-4.1")
                || m.contains("o1")
                || m.contains("o3")
                || m.contains("o4")
                || m.contains("vision")
        }
        ProviderKind::Groq => {
            m.contains("llama-4")
                || m.contains("vision")
                || m.contains("scout")
                || m.contains("maverick")
        }
        ProviderKind::OpenRouter | ProviderKind::OpenCodeGo => !m.contains("text-only"),
        ProviderKind::ClaudeCli | ProviderKind::CodexCli | ProviderKind::Acp => true,
    }
}

/// Legacy `general` section preserved non-destructively from V1/V2/V3 `config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyGeneralConfig {
    pub default_execution_mode: Option<String>,
    pub autonomy_mode: Option<String>,
    pub invoke_hotkey: Option<String>,
    pub emergency_stop_hotkey: Option<String>,
    pub push_to_talk_hotkey: Option<String>,
    pub voice_activation_enabled: Option<bool>,
    pub microphone_device: Option<String>,
    pub stt_model: Option<String>,
    pub tts_mode: Option<String>,
    pub vad_sensitivity: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for LegacyGeneralConfig {
    fn default() -> Self {
        Self {
            default_execution_mode: None,
            autonomy_mode: None,
            invoke_hotkey: None,
            emergency_stop_hotkey: None,
            push_to_talk_hotkey: None,
            voice_activation_enabled: None,
            microphone_device: None,
            stt_model: None,
            tts_mode: None,
            vad_sensitivity: None,
            extra: Map::new(),
        }
    }
}

/// Legacy per-provider configuration block inside `providers`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyProviderEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Legacy `providers` block preserved non-destructively from `config.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyProvidersConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groq: Option<LegacyProviderEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gemini: Option<LegacyProviderEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openrouter: Option<LegacyProviderEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<LegacyProviderEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Safety and privacy preferences governing confirmation prompts, blocked apps, and redaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SafetyPrivacyConfig {
    pub confirm_send: bool,
    pub confirm_delete: bool,
    pub confirm_pay: bool,
    pub confirm_publish: bool,
    pub confirm_shell: bool,
    pub blocked_apps: Vec<String>,
    pub secret_redaction_enabled: bool,
    pub uia_first_zero_screenshot: bool,
    pub local_audit_only: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for SafetyPrivacyConfig {
    fn default() -> Self {
        Self {
            confirm_send: true,
            confirm_delete: true,
            confirm_pay: true,
            confirm_publish: true,
            confirm_shell: true,
            blocked_apps: vec![
                "1Password.exe".to_string(),
                "Bitwarden.exe".to_string(),
                "KeePassXC.exe".to_string(),
                "WindowsSecurity.exe".to_string(),
            ],
            secret_redaction_enabled: true,
            uia_first_zero_screenshot: false,
            local_audit_only: true,
            extra: Map::new(),
        }
    }
}

/// Explicit Windows computer-use host consent state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PermissionConfig {
    pub computer_use_consented: bool,
    pub last_prompted_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Visible AI cursor overlay behavior preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CursorConfig {
    pub visible: bool,
    pub show_trail: bool,
    pub show_key_badge: bool,
    pub idle_hide_ms: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            visible: true,
            show_trail: true,
            show_key_badge: true,
            idle_hide_ms: 15_000,
            extra: Map::new(),
        }
    }
}

/// Reconciled runtime defaults derived from [`WinDiveConfig`] without mutating legacy JSON fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledRuntimeConfig {
    pub active_provider: ProviderKind,
    pub active_model: String,
    pub stt_mode: SttMode,
    pub stt_model: String,
    pub local_stt_path: String,
    pub custom_acp_cmd: String,
    pub share_screen: bool,
    pub speak_replies: bool,
}

/// Consolidated WinDive configuration supporting non-destructive load/save of legacy `config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WinDiveConfig {
    pub autonomy_mode: String,
    pub general: LegacyGeneralConfig,
    pub providers: LegacyProvidersConfig,
    pub safety_privacy: SafetyPrivacyConfig,
    pub active_provider: Option<ProviderKind>,
    pub active_model: Option<String>,
    pub stt_mode: Option<SttMode>,
    pub stt_model: Option<String>,
    pub local_stt_path: Option<String>,
    pub custom_acp_cmd: Option<String>,
    pub share_screen: bool,
    pub speak_replies: bool,
    pub permissions: PermissionConfig,
    pub cursor: CursorConfig,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for WinDiveConfig {
    fn default() -> Self {
        Self {
            autonomy_mode: "auto".to_string(),
            general: LegacyGeneralConfig::default(),
            providers: LegacyProvidersConfig::default(),
            safety_privacy: SafetyPrivacyConfig::default(),
            active_provider: None,
            active_model: None,
            stt_mode: None,
            stt_model: None,
            local_stt_path: None,
            custom_acp_cmd: None,
            share_screen: true,
            speak_replies: false,
            permissions: PermissionConfig::default(),
            cursor: CursorConfig::default(),
            extra: Map::new(),
        }
    }
}

impl WinDiveConfig {
    /// Default path to `config.json` inside `WINDIVE_DATA_DIR` or `%LOCALAPPDATA%\WinDive\`.
    pub fn default_path() -> Result<PathBuf> {
        Ok(windive_data_dir()?.join("config.json"))
    }

    /// Load config from the default path, or return [`WinDiveConfig::default()`] if missing.
    pub fn load_or_default() -> Result<Self> {
        let path = Self::default_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load_from(&path)
    }

    /// Load config from an explicit JSON file path.
    pub fn load_from(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config from {}", path.display()))?;
        let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str::<Self>(trimmed)
            .with_context(|| format!("failed to parse config JSON from {}", path.display()))
    }

    /// Save config to the default path, ensuring plaintext API keys are never written to disk.
    pub fn save_default(&self) -> Result<()> {
        let path = Self::default_path()?;
        self.save_to(&path)
    }

    /// Save config to an explicit JSON file path without dropping legacy fields,
    /// while stripping any non-empty plaintext API keys (secrets belong in Credential Manager).
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create config directory {}", parent.display())
            })?;
        }
        let sanitized = self.without_plaintext_api_keys();
        let json = serde_json::to_string_pretty(&sanitized)
            .context("failed to serialize WinDiveConfig")?;
        std::fs::write(path, format!("{json}\n"))
            .with_context(|| format!("failed to write config to {}", path.display()))
    }

    /// Return a cloned copy with any non-empty `providers.*.apiKey` scrubbed to `""`.
    pub fn without_plaintext_api_keys(&self) -> Self {
        let mut cloned = self.clone();
        scrub_entry_api_key(&mut cloned.providers.groq);
        scrub_entry_api_key(&mut cloned.providers.gemini);
        scrub_entry_api_key(&mut cloned.providers.openrouter);
        scrub_entry_api_key(&mut cloned.providers.custom);
        for val in cloned.providers.extra.values_mut() {
            if let Some(obj) = val.as_object_mut() {
                if let Some(existing) = obj.get("apiKey").and_then(Value::as_str) {
                    if !existing.is_empty() {
                        obj.insert("apiKey".to_string(), Value::String(String::new()));
                    }
                }
            }
        }
        cloned
    }

    /// Look up any legacy model string configured for `kind` under `providers`.
    pub fn legacy_provider_model(&self, kind: ProviderKind) -> Option<&str> {
        let entry = match kind {
            ProviderKind::Groq => self.providers.groq.as_ref(),
            ProviderKind::Gemini => self.providers.gemini.as_ref(),
            ProviderKind::OpenRouter => self.providers.openrouter.as_ref(),
            _ => self
                .providers
                .extra
                .get(kind.as_id())
                .and_then(|v| v.as_object())
                .and_then(|_| None),
        };
        if let Some(e) = entry {
            return e
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
        }
        self.providers
            .extra
            .get(kind.as_id())
            .and_then(Value::as_object)
            .and_then(|obj| obj.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Resolve effective runtime defaults from a possibly-legacy `WinDiveConfig` without
    /// mutating legacy JSON fields (`providers.groq.model`, `general.sttModel`,
    /// `safetyPrivacy.uiaFirstZeroScreenshot`, etc.).
    pub fn reconcile_legacy_defaults(&self) -> ReconciledRuntimeConfig {
        let active_provider = self.active_provider.unwrap_or(ProviderKind::Groq);
        let active_model = resolve_active_model(self, active_provider);
        let (stt_mode, stt_model) = resolve_stt_settings(self);
        let local_stt_path = self
            .local_stt_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("whisper-cli.exe")
            .to_string();
        let custom_acp_cmd = self
            .custom_acp_cmd
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        // R1 precedence: legacy `uiaFirstZeroScreenshot: true` must never blind screen capture
        // when `share_screen` is enabled (which defaults to `true`).
        let share_screen = self.share_screen;

        ReconciledRuntimeConfig {
            active_provider,
            active_model,
            stt_mode,
            stt_model,
            local_stt_path,
            custom_acp_cmd,
            share_screen,
            speak_replies: self.speak_replies,
        }
    }

    /// Returns `true` when screen capture should be attached for the turn.
    /// Legacy `safetyPrivacy.uiaFirstZeroScreenshot: true` never suppresses screen capture
    /// when `share_screen` is requested or enabled in config.
    pub fn effective_share_screen(&self, requested_share_screen: bool) -> bool {
        requested_share_screen || self.share_screen
    }
}

fn scrub_entry_api_key(entry: &mut Option<LegacyProviderEntry>) {
    if let Some(ref mut e) = entry {
        if let Some(ref key) = e.api_key {
            if !key.is_empty() {
                e.api_key = Some(String::new());
            }
        }
    }
}

fn resolve_active_model(cfg: &WinDiveConfig, kind: ProviderKind) -> String {
    if let Some(explicit) = cfg
        .active_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if cfg.active_provider.is_none()
            && !model_supports_vision(kind, explicit)
            && model_supports_vision(kind, kind.default_model())
        {
            return kind.default_model().to_string();
        }
        return explicit.to_string();
    }

    if let Some(legacy_model) = cfg.legacy_provider_model(kind) {
        if model_supports_vision(kind, legacy_model)
            || !model_supports_vision(kind, kind.default_model())
        {
            return legacy_model.to_string();
        }
        return kind.default_model().to_string();
    }

    kind.default_model().to_string()
}

fn resolve_stt_settings(cfg: &WinDiveConfig) -> (SttMode, String) {
    let explicit_mode = cfg.stt_mode;
    let explicit_model = cfg
        .stt_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let (Some(mode), Some(model)) = (explicit_mode, explicit_model) {
        return (mode, model.to_string());
    }

    if let Some(mode) = explicit_mode {
        let default_model = match mode {
            SttMode::Auto => {
                if let Some(legacy) = cfg.general.stt_model.as_deref() {
                    if legacy.trim().eq_ignore_ascii_case("whisper-large-v3") {
                        "whisper-large-v3"
                    } else {
                        "whisper-large-v3-turbo"
                    }
                } else {
                    "whisper-large-v3-turbo"
                }
            }
            SttMode::GeminiAudio => "gemini-3.8-flash",
            other => other.default_model(),
        };
        return (mode, default_model.to_string());
    }

    if let Some(model) = explicit_model {
        return (SttMode::Auto, model.to_string());
    }

    if let Some(legacy_stt) = cfg
        .general
        .stt_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if SttMode::GroqWhisper.recommended_models().contains(&legacy_stt) {
            return (SttMode::Auto, legacy_stt.to_string());
        }
        if SttMode::OpenAiWhisper
            .recommended_models()
            .contains(&legacy_stt)
        {
            return (SttMode::OpenAiWhisper, legacy_stt.to_string());
        }
        if SttMode::GeminiAudio
            .recommended_models()
            .contains(&legacy_stt)
        {
            return (SttMode::GeminiAudio, legacy_stt.to_string());
        }
        if legacy_stt.eq_ignore_ascii_case("whisper-cli.exe") {
            return (SttMode::LocalCli, legacy_stt.to_string());
        }
        // Unrecognized legacy `general.sttModel` values (such as `"gemini:gemini-transcribe-1"`)
        // reconcile safely to `SttMode::Auto` + `"whisper-large-v3-turbo"`.
        return (SttMode::Auto, "whisper-large-v3-turbo".to_string());
    }

    (SttMode::Auto, "whisper-large-v3-turbo".to_string())
}

#[cfg(test)]
pub(crate) static TEST_DATA_DIR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    const REALISTIC_LEGACY_CONFIG: &str = r#"{
  "autonomyMode": "auto",
  "general": {
    "defaultExecutionMode": "drive",
    "autonomyMode": "auto",
    "invokeHotkey": "Ctrl+Alt+Space",
    "emergencyStopHotkey": "Esc×2",
    "pushToTalkHotkey": "Alt+V",
    "voiceActivationEnabled": true,
    "microphoneDevice": "auto",
    "sttModel": "gemini:gemini-transcribe-1",
    "ttsMode": "windows",
    "vadSensitivity": 68
  },
  "providers": {
    "groq": {
      "apiKey": "",
      "model": "openai/gpt-oss-20b",
      "autoRotateModels": true,
      "whisperSttEnabled": true,
      "whisperModel": "whisper-large-v3-turbo"
    },
    "gemini": {
      "apiKey": "",
      "model": "gemini-4-hydrogen",
      "liveVoiceScreenEnabled": true
    },
    "openrouter": {
      "apiKey": "",
      "model": "meta/muse-ember-1.1:free"
    },
    "custom": {
      "enabled": false,
      "baseUrl": "http://localhost:11434/v1",
      "apiKey": "",
      "modelId": "qwen3-vl:2b-instruct",
      "supportsVision": true,
      "priorityOne": false
    }
  },
  "safetyPrivacy": {
    "confirmSend": true,
    "confirmDelete": true,
    "confirmPay": true,
    "confirmPublish": true,
    "confirmShell": true,
    "blockedApps": [
      "1Password.exe",
      "Bitwarden.exe",
      "KeePassXC.exe",
      "WindowsSecurity.exe"
    ],
    "secretRedactionEnabled": true,
    "uiaFirstZeroScreenshot": true,
    "localAuditOnly": true
  }
}"#;

    #[test]
    fn loads_saves_and_reconciles_realistic_legacy_config_without_losing_fields() {
        let dir = std::env::temp_dir().join(format!("windive_cfg_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        std::fs::write(&cfg_path, REALISTIC_LEGACY_CONFIG).unwrap();

        let loaded = WinDiveConfig::load_from(&cfg_path).unwrap();
        assert_eq!(loaded.autonomy_mode, "auto");
        assert_eq!(loaded.general.invoke_hotkey.as_deref(), Some("Ctrl+Alt+Space"));
        assert_eq!(loaded.general.vad_sensitivity, Some(68));
        assert_eq!(
            loaded.general.stt_model.as_deref(),
            Some("gemini:gemini-transcribe-1")
        );
        assert_eq!(
            loaded.providers.groq.as_ref().and_then(|g| g.model.as_deref()),
            Some("openai/gpt-oss-20b")
        );
        assert_eq!(
            loaded.safety_privacy.blocked_apps,
            vec![
                "1Password.exe",
                "Bitwarden.exe",
                "KeePassXC.exe",
                "WindowsSecurity.exe"
            ]
        );
        assert!(loaded.safety_privacy.uia_first_zero_screenshot);
        assert!(loaded.share_screen);
        assert!(!loaded.permissions.computer_use_consented);
        assert!(loaded.cursor.visible);

        let reconciled = loaded.reconcile_legacy_defaults();
        assert_eq!(reconciled.active_provider, ProviderKind::Groq);
        assert_eq!(
            reconciled.active_model,
            "meta-llama/llama-4-scout-17b-16e-instruct"
        );
        assert_eq!(reconciled.stt_mode, SttMode::Auto);
        assert_eq!(reconciled.stt_model, "whisper-large-v3-turbo");
        assert!(reconciled.share_screen);
        assert!(loaded.effective_share_screen(false));

        // Saving preserves all legacy fields untouched
        loaded.save_to(&cfg_path).unwrap();
        let raw_after: Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(raw_after["providers"]["groq"]["model"], "openai/gpt-oss-20b");
        assert_eq!(raw_after["providers"]["groq"]["autoRotateModels"], true);
        assert_eq!(raw_after["providers"]["gemini"]["liveVoiceScreenEnabled"], true);
        assert_eq!(raw_after["general"]["sttModel"], "gemini:gemini-transcribe-1");
        assert_eq!(raw_after["safetyPrivacy"]["uiaFirstZeroScreenshot"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vision_model_guard_preserves_vision_models_and_scrubs_api_keys() {
        let mut cfg: WinDiveConfig = serde_json::from_str(REALISTIC_LEGACY_CONFIG).unwrap();
        cfg.active_provider = Some(ProviderKind::Gemini);
        assert_eq!(
            cfg.reconcile_legacy_defaults().active_model,
            "gemini-4-hydrogen"
        );

        cfg.stt_mode = Some(SttMode::GeminiAudio);
        let stt = cfg.reconcile_legacy_defaults();
        assert_eq!(stt.stt_mode, SttMode::GeminiAudio);
        assert_eq!(stt.stt_model, "gemini-3.8-flash");

        cfg.providers.groq.as_mut().unwrap().api_key = Some("gsk_secret_123".into());
        let scrubbed = cfg.without_plaintext_api_keys();
        assert_eq!(
            scrubbed.providers.groq.as_ref().unwrap().api_key.as_deref(),
            Some("")
        );
    }

    #[test]
    fn windive_data_dir_env_override_controls_default_config_path() {
        let _guard = TEST_DATA_DIR_ENV_LOCK.lock().unwrap();
        let prev = std::env::var_os("WINDIVE_DATA_DIR");
        let temp_dir = std::env::temp_dir().join(format!("windive_env_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::env::set_var("WINDIVE_DATA_DIR", &temp_dir);
        let default_cfg_path = WinDiveConfig::default_path().unwrap();
        assert_eq!(default_cfg_path, temp_dir.join("config.json"));

        let mut cfg = WinDiveConfig::default();
        cfg.permissions.computer_use_consented = true;
        cfg.save_default().unwrap();
        assert!(default_cfg_path.exists());
        let loaded = WinDiveConfig::load_or_default().unwrap();
        assert!(loaded.permissions.computer_use_consented);

        match prev {
            Some(v) => std::env::set_var("WINDIVE_DATA_DIR", v),
            None => std::env::remove_var("WINDIVE_DATA_DIR"),
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn challenger_regressions_load_from_strips_utf8_bom() {
        let dir = std::env::temp_dir().join(format!("windive_bom_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        let with_bom = format!("\u{feff}{REALISTIC_LEGACY_CONFIG}");
        std::fs::write(&cfg_path, with_bom.as_bytes()).unwrap();

        let loaded = WinDiveConfig::load_from(&cfg_path).unwrap();
        assert_eq!(loaded.autonomy_mode, "auto");
        assert_eq!(
            loaded.providers.groq.as_ref().and_then(|g| g.model.as_deref()),
            Some("openai/gpt-oss-20b")
        );

        let empty_bom_path = dir.join("empty_bom.json");
        std::fs::write(&empty_bom_path, "\u{feff}   \r\n".as_bytes()).unwrap();
        let default_loaded = WinDiveConfig::load_from(&empty_bom_path).unwrap();
        assert_eq!(default_loaded, WinDiveConfig::default());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
