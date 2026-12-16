use serde::{Deserialize, Serialize};

/// Supported LLM and agent providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    Groq,
    OpenRouter,
    OpenAi,
    Anthropic,
    Gemini,
    OpenCodeGo,
    ClaudeCli,
    CodexCli,
    Acp,
}

impl ProviderKind {
    /// All supported providers in display order.
    pub const fn all() -> &'static [ProviderKind] {
        &[
            ProviderKind::Groq,
            ProviderKind::OpenRouter,
            ProviderKind::OpenAi,
            ProviderKind::Anthropic,
            ProviderKind::Gemini,
            ProviderKind::OpenCodeGo,
            ProviderKind::ClaudeCli,
            ProviderKind::CodexCli,
            ProviderKind::Acp,
        ]
    }

    /// Stable string identifier for the provider.
    pub fn as_id(&self) -> &'static str {
        match self {
            ProviderKind::Groq => "groq",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::OpenAi => "openai",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Gemini => "gemini",
            ProviderKind::OpenCodeGo => "opencode-go",
            ProviderKind::ClaudeCli => "claude-cli",
            ProviderKind::CodexCli => "codex-cli",
            ProviderKind::Acp => "acp",
        }
    }

    /// Human-readable provider name.
    pub fn display_name(&self) -> &'static str {
        match self {
            ProviderKind::Groq => "Groq",
            ProviderKind::OpenRouter => "OpenRouter",
            ProviderKind::OpenAi => "OpenAI",
            ProviderKind::Anthropic => "Anthropic",
            ProviderKind::Gemini => "Google Gemini",
            ProviderKind::OpenCodeGo => "OpenCode Go",
            ProviderKind::ClaudeCli => "Claude Code CLI",
            ProviderKind::CodexCli => "Codex CLI",
            ProviderKind::Acp => "ACP Agent",
        }
    }

    /// Returns `true` when the provider calls an HTTP API directly using an API key.
    pub fn is_direct_api(&self) -> bool {
        matches!(
            self,
            ProviderKind::Groq
                | ProviderKind::OpenRouter
                | ProviderKind::OpenAi
                | ProviderKind::Anthropic
                | ProviderKind::Gemini
                | ProviderKind::OpenCodeGo
        )
    }

    /// Default model identifier for this provider.
    pub fn default_model(&self) -> &'static str {
        match self {
            ProviderKind::Groq => "meta-llama/llama-4-scout-17b-16e-instruct",
            ProviderKind::OpenRouter => "meta-llama/llama-3.3-70b-instruct:free",
            ProviderKind::OpenAi => "gpt-6.2-sol",
            ProviderKind::Anthropic => "claude-sonnet-5-5",
            ProviderKind::Gemini => "gemini-3.8-flash",
            ProviderKind::OpenCodeGo => "opencode-go/kimi-k3",
            ProviderKind::ClaudeCli => "sonnet",
            ProviderKind::CodexCli => "gpt-6-luna",
            ProviderKind::Acp => "default",
        }
    }

    /// Free or free-tier model identifiers for this provider.
    pub fn free_models(&self) -> &'static [&'static str] {
        match self {
            ProviderKind::Groq => &[
                "llama-3.3-70b-versatile",
                "meta-llama/llama-4-scout-17b-16e-instruct",
                "llama-3.1-8b-instant",
                "openai/gpt-oss-20b",
                "openai/gpt-oss-120b",
            ],
            ProviderKind::Gemini => &[
                "gemini-3.8-flash",
                "gemini-flash-latest",
                "gemini-4-hydrogen",
            ],
            ProviderKind::OpenRouter => &[
                "meta-llama/llama-3.3-70b-instruct:free",
                "google/gemini-3.8-flash:free",
                "deepseek/deepseek-r1:free",
                "qwen/qwen3-235b-a22b:free",
            ],
            ProviderKind::Anthropic
            | ProviderKind::OpenAi
            | ProviderKind::OpenCodeGo
            | ProviderKind::ClaudeCli
            | ProviderKind::CodexCli => &[],
            ProviderKind::Acp => &["default"],
        }
    }

    /// Paid or frontier model identifiers for this provider.
    pub fn paid_models(&self) -> &'static [&'static str] {
        match self {
            ProviderKind::Groq => &[],
            ProviderKind::Gemini => &["gemini-4-neon", "gemini-4-carbon"],
            ProviderKind::OpenRouter => &[
                "google/gemini-4-neon",
                "anthropic/claude-sonnet-5-5",
                "openai/gpt-6.2-sol",
                "anthropic/claude-opus-5-5",
                "openai/gpt-6.3-astra",
            ],
            ProviderKind::Anthropic => &[
                "claude-haiku-5-5",
                "claude-sonnet-5-5",
                "claude-opus-5-5",
                "claude-fable-5-2",
            ],
            ProviderKind::OpenAi => &[
                "gpt-6-luna",
                "gpt-6.1-terra",
                "gpt-6.2-sol",
                "gpt-6.3-astra",
            ],
            ProviderKind::OpenCodeGo => &[
                "opencode-go/kimi-k3",
                "opencode-go/kimi-k3.1-pro",
                "opencode-go/claude-haiku-5-5",
            ],
            ProviderKind::ClaudeCli => &[
                "sonnet",
                "haiku",
                "opus",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-opus-5-5",
            ],
            ProviderKind::CodexCli => &["gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra"],
            ProviderKind::Acp => &[],
        }
    }

    /// Recommended model identifiers for this provider (free models first, then paid).
    pub fn recommended_models(&self) -> &'static [&'static str] {
        match self {
            ProviderKind::Groq => &[
                "llama-3.3-70b-versatile",
                "meta-llama/llama-4-scout-17b-16e-instruct",
                "llama-3.1-8b-instant",
                "openai/gpt-oss-20b",
                "openai/gpt-oss-120b",
            ],
            ProviderKind::OpenRouter => &[
                "meta-llama/llama-3.3-70b-instruct:free",
                "google/gemini-3.8-flash:free",
                "deepseek/deepseek-r1:free",
                "qwen/qwen3-235b-a22b:free",
                "google/gemini-4-neon",
                "anthropic/claude-sonnet-5-5",
                "openai/gpt-6.2-sol",
                "anthropic/claude-opus-5-5",
                "openai/gpt-6.3-astra",
            ],
            ProviderKind::OpenAi => &[
                "gpt-6-luna",
                "gpt-6.1-terra",
                "gpt-6.2-sol",
                "gpt-6.3-astra",
            ],
            ProviderKind::Anthropic => &[
                "claude-haiku-5-5",
                "claude-sonnet-5-5",
                "claude-opus-5-5",
                "claude-fable-5-2",
            ],
            ProviderKind::Gemini => &[
                "gemini-3.8-flash",
                "gemini-flash-latest",
                "gemini-4-hydrogen",
                "gemini-4-neon",
                "gemini-4-carbon",
            ],
            ProviderKind::OpenCodeGo => &[
                "opencode-go/kimi-k3",
                "opencode-go/kimi-k3.1-pro",
                "opencode-go/claude-haiku-5-5",
            ],
            ProviderKind::ClaudeCli => &[
                "sonnet",
                "haiku",
                "opus",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-opus-5-5",
            ],
            ProviderKind::CodexCli => &["gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra"],
            ProviderKind::Acp => &["default"],
        }
    }
}

/// Speech-to-text transcription backend mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SttMode {
    #[default]
    Auto,
    GroqWhisper,
    GeminiAudio,
    OpenAiWhisper,
    LocalCli,
}

impl SttMode {
    /// Default model identifier for this STT backend.
    pub fn default_model(&self) -> &'static str {
        match self {
            SttMode::Auto => "auto",
            SttMode::GroqWhisper => "whisper-large-v3-turbo",
            SttMode::GeminiAudio => "gemini-3.8-flash",
            SttMode::OpenAiWhisper => "gpt-4o-mini-transcribe",
            SttMode::LocalCli => "whisper-cli.exe",
        }
    }

    /// Recommended model identifiers for this STT backend.
    pub fn recommended_models(&self) -> &'static [&'static str] {
        match self {
            SttMode::Auto => &["auto"],
            SttMode::GroqWhisper => &["whisper-large-v3-turbo", "whisper-large-v3"],
            SttMode::GeminiAudio => &[
                "gemini-3.8-flash",
                "gemini-flash-latest",
                "gemini-4-neon",
            ],
            SttMode::OpenAiWhisper => &["gpt-4o-mini-transcribe", "whisper-1"],
            SttMode::LocalCli => &["whisper-cli.exe"],
        }
    }
}

/// Safety classification for a desktop action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiskLevel {
    Safe,
    RequiresConfirmation,
}

/// Action emitted by the local intent parser or LLM turn engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DesktopAction {
    Respond {
        text: String,
    },
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: Option<String>,
        #[serde(rename = "doubleClick")]
        double_click: Option<bool>,
    },
    Drag {
        #[serde(rename = "fromX")]
        from_x: i32,
        #[serde(rename = "fromY")]
        from_y: i32,
        #[serde(rename = "toX")]
        to_x: i32,
        #[serde(rename = "toY")]
        to_y: i32,
    },
    TypeText {
        text: String,
    },
    Shortcut {
        keys: Vec<String>,
    },
    Scroll {
        delta: i32,
    },
    OpenApp {
        name: String,
    },
    OpenUrl {
        url: String,
    },
    Wait {
        #[serde(rename = "durationMs")]
        duration_ms: u64,
    },
    Annotate {
        kind: String,
        x: i32,
        y: i32,
        width: Option<i32>,
        height: Option<i32>,
        #[serde(rename = "toX")]
        to_x: Option<i32>,
        #[serde(rename = "toY")]
        to_y: Option<i32>,
        label: Option<String>,
        #[serde(rename = "colorHex")]
        color_hex: Option<String>,
    },
    ClearAnnotations,
    PressKey {
        key: String,
        #[serde(default)]
        modifiers: Option<Vec<String>>,
    },
    KeyDown {
        key: String,
    },
    KeyUp {
        key: String,
    },
    ClickElement {
        #[serde(rename = "elementIndex")]
        element_index: usize,
        #[serde(default)]
        button: Option<String>,
        #[serde(default, rename = "doubleClick")]
        double_click: Option<bool>,
    },
    FocusWindow {
        #[serde(rename = "titleOrProcess")]
        title_or_process: String,
    },
}

/// Interactive or labeled UI Automation element snapshot with physical screen coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiElementInfo {
    pub index: usize,
    pub control_type: String,
    pub name: String,
    pub automation_id: Option<String>,
    pub value_redacted: Option<String>,
    pub is_password: bool,
    pub enabled: bool,
    pub in_web_content: bool,
    pub actions: Vec<String>,
    pub cx: i32,
    pub cy: i32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Active browser window/page context extracted via UI Automation and window inspection.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserContext {
    pub is_browser: bool,
    pub browser_name: Option<String>,
    pub page_title: Option<String>,
    pub url: Option<String>,
    pub interactive_count: usize,
}

/// Windows OS / host permissions and capability checks required by WinDive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionKind {
    #[default]
    InteractiveSession,
    ScreenCapture,
    Microphone,
    UiAutomationAndUipi,
    ComputerUseConsent,
}

/// Individual permission status entry surfaced to the user for explicit action/grant.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PermissionItem {
    pub kind: PermissionKind,
    pub label: String,
    pub granted: bool,
    pub required: bool,
    pub can_request_in_app: bool,
    pub settings_uri: Option<String>,
    pub action_label: Option<String>,
    pub detail: String,
}

/// Aggregated Windows permissions, interactive session, and UIPI elevation report.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PermissionReport {
    pub all_required_granted: bool,
    pub session_id: Option<u32>,
    pub integrity_level: String,
    pub is_elevated: bool,
    pub target_requires_elevation: bool,
    pub target_window_label: Option<String>,
    pub items: Vec<PermissionItem>,
}

/// Live state emitted by the low-level mouse monitor thread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MouseMonitorState {
    pub x: i32,
    pub y: i32,
    pub left_down: bool,
    pub right_down: bool,
    pub middle_down: bool,
    pub ai_controlling: bool,
    pub user_override_active: bool,
    pub pause_reason: Option<String>,
    pub last_user_event_ms: u64,
}

/// Snapshot of the current screen, foreground browser/window, top UI elements, and permissions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenContextPreview {
    pub active_window_title: Option<String>,
    pub active_process: Option<String>,
    pub screen_x: i32,
    pub screen_y: i32,
    pub screen_width: i32,
    pub screen_height: i32,
    pub browser_context: Option<BrowserContext>,
    pub ui_element_count: usize,
    pub top_elements: Vec<UiElementInfo>,
    pub capture_available: bool,
    pub permissions: PermissionReport,
}

/// Visual overlay annotation emitted by the autonomous step engine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenAnnotation {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub width: Option<i32>,
    #[serde(default)]
    pub height: Option<i32>,
    #[serde(default)]
    pub to_x: Option<i32>,
    #[serde(default)]
    pub to_y: Option<i32>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub color_hex: Option<String>,
}

/// Outcome recorded after executing an action in a multi-step loop.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionOutcome {
    #[serde(default)]
    pub action_label: String,
    #[serde(default)]
    pub succeeded: bool,
    #[serde(default)]
    pub detail: String,
}

/// Structured autonomous step decision returned by the model.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepDecision {
    #[serde(default)]
    pub status_label: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub actions: Vec<DesktopAction>,
    #[serde(default)]
    pub annotations: Vec<ScreenAnnotation>,
    #[serde(default)]
    pub needs_verification: bool,
    #[serde(default)]
    pub done: bool,
}

/// Request payload for executing a user turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRequest {
    pub prompt: String,
    pub provider: ProviderKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub share_screen: bool,
    #[serde(default)]
    pub screenshot_base64: Option<String>,
    #[serde(default)]
    pub active_window_title: Option<String>,
    #[serde(default)]
    pub active_process: Option<String>,
    #[serde(default)]
    pub screen_x: Option<i32>,
    #[serde(default)]
    pub screen_y: Option<i32>,
    #[serde(default)]
    pub screen_width: Option<i32>,
    #[serde(default)]
    pub screen_height: Option<i32>,
    #[serde(default)]
    pub image_width: Option<i32>,
    #[serde(default)]
    pub image_height: Option<i32>,
    #[serde(default)]
    pub open_windows: Vec<String>,
    #[serde(default)]
    pub ui_tree: Option<String>,
    #[serde(default)]
    pub browser_context: Option<BrowserContext>,
    #[serde(default)]
    pub ui_elements: Vec<UiElementInfo>,
    #[serde(default)]
    pub conversation_history: Vec<MemoryEntry>,
    #[serde(default)]
    pub step_index: usize,
    #[serde(default)]
    pub max_steps: usize,
    #[serde(default)]
    pub previous_outcomes: Vec<ActionOutcome>,
}

impl Default for TurnRequest {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            provider: ProviderKind::Groq,
            model: None,
            share_screen: false,
            screenshot_base64: None,
            active_window_title: None,
            active_process: None,
            screen_x: None,
            screen_y: None,
            screen_width: None,
            screen_height: None,
            image_width: None,
            image_height: None,
            open_windows: Vec::new(),
            ui_tree: None,
            browser_context: None,
            ui_elements: Vec::new(),
            conversation_history: Vec::new(),
            step_index: 0,
            max_steps: 0,
            previous_outcomes: Vec::new(),
        }
    }
}

/// Response returned after executing or staging a turn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnResponse {
    pub id: String,
    pub message: String,
    pub actions: Vec<DesktopAction>,
    pub pending_confirmation: Option<PendingAction>,
    pub provider_used: String,
    pub model_used: String,
    pub local_only: bool,
    #[serde(default)]
    pub ground_truth_summary: Option<String>,
    #[serde(default)]
    pub blocked_by_permission: Option<PermissionReport>,
}

/// An action awaiting explicit user confirmation before execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingAction {
    pub id: String,
    pub summary: String,
    pub action: DesktopAction,
    pub risk: RiskLevel,
}

/// A persisted conversation turn in local memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    pub id: String,
    pub timestamp: String,
    pub prompt: String,
    pub response: String,
    pub provider: String,
}

/// Configuration and availability status for a single provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub kind: ProviderKind,
    pub name: String,
    pub configured: bool,
    pub is_direct_api: bool,
    pub default_model: String,
    pub free_models: Vec<String>,
    pub paid_models: Vec<String>,
    pub available_models: Vec<String>,
    pub detail: Option<String>,
}

/// Discovery information for an ACP-compatible local agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpAgentInfo {
    pub id: String,
    pub name: String,
    pub command: String,
    pub detected: bool,
    pub detail: String,
}

/// Individual diagnostic check result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// Aggregated diagnostic report for `windive doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_kind_helpers_match_spec() {
        assert_eq!(ProviderKind::Groq.as_id(), "groq");
        assert_eq!(ProviderKind::Groq.display_name(), "Groq");
        assert!(ProviderKind::Groq.is_direct_api());
        assert_eq!(
            ProviderKind::Groq.default_model(),
            "meta-llama/llama-4-scout-17b-16e-instruct"
        );
        assert!(ProviderKind::Groq
            .free_models()
            .contains(&"meta-llama/llama-4-scout-17b-16e-instruct"));
        assert!(ProviderKind::Groq
            .free_models()
            .contains(&"openai/gpt-oss-120b"));
        assert_eq!(ProviderKind::Gemini.default_model(), "gemini-3.8-flash");
        assert_eq!(ProviderKind::Anthropic.default_model(), "claude-sonnet-5-5");
        assert_eq!(ProviderKind::OpenAi.default_model(), "gpt-6.2-sol");
        assert_eq!(
            ProviderKind::OpenRouter.default_model(),
            "meta-llama/llama-3.3-70b-instruct:free"
        );
        assert_eq!(
            ProviderKind::OpenCodeGo.default_model(),
            "opencode-go/kimi-k3"
        );
        assert_eq!(ProviderKind::ClaudeCli.default_model(), "sonnet");
        assert_eq!(ProviderKind::CodexCli.default_model(), "gpt-6-luna");
        assert_eq!(ProviderKind::Acp.default_model(), "default");

        for provider in ProviderKind::all() {
            let free = provider.free_models();
            let paid = provider.paid_models();
            let recommended = provider.recommended_models();
            assert!(!recommended.is_empty());
            let mut combined = Vec::with_capacity(free.len() + paid.len());
            combined.extend_from_slice(free);
            combined.extend_from_slice(paid);
            assert_eq!(recommended, combined.as_slice());
            assert!(recommended.contains(&provider.default_model()));
        }

        assert!(!ProviderKind::ClaudeCli.is_direct_api());
        assert!(!ProviderKind::CodexCli.is_direct_api());
        assert!(!ProviderKind::Acp.is_direct_api());
        assert_eq!(ProviderKind::all().len(), 9);
    }

    #[test]
    fn stt_mode_helpers_and_serde_match_spec() {
        assert_eq!(SttMode::default(), SttMode::Auto);
        let modes = [
            (SttMode::Auto, "auto"),
            (SttMode::GroqWhisper, "whisper-large-v3-turbo"),
            (SttMode::GeminiAudio, "gemini-3.8-flash"),
            (SttMode::OpenAiWhisper, "gpt-4o-mini-transcribe"),
            (SttMode::LocalCli, "whisper-cli.exe"),
        ];

        for (mode, expected_default) in modes {
            assert_eq!(mode.default_model(), expected_default);
            let recommended = mode.recommended_models();
            assert!(!recommended.is_empty());
            assert_eq!(recommended[0], expected_default);

            let json = serde_json::to_value(mode).unwrap();
            let roundtrip: SttMode = serde_json::from_value(json).unwrap();
            assert_eq!(roundtrip, mode);
        }
    }

    #[test]
    fn desktop_action_serializes_with_camel_case_tag() {
        let action = DesktopAction::Click {
            x: 120,
            y: 340,
            button: Some("left".to_string()),
            double_click: Some(true),
        };
        let json = serde_json::to_value(&action).unwrap();
        assert_eq!(json["type"], "click");
        assert_eq!(json["x"], 120);
        assert_eq!(json["y"], 340);
        assert_eq!(json["doubleClick"], true);

        let roundtrip: DesktopAction = serde_json::from_value(json).unwrap();
        assert_eq!(roundtrip, action);

        let new_actions = vec![
            DesktopAction::Move { x: 42, y: 84 },
            DesktopAction::Drag {
                from_x: 10,
                from_y: 20,
                to_x: 300,
                to_y: 400,
            },
            DesktopAction::Wait { duration_ms: 500 },
            DesktopAction::Annotate {
                kind: "targetRing".into(),
                x: 120,
                y: 240,
                width: Some(80),
                height: Some(36),
                to_x: None,
                to_y: None,
                label: Some("Search".into()),
                color_hex: Some("#38bdf8".into()),
            },
            DesktopAction::ClearAnnotations,
            DesktopAction::PressKey {
                key: "enter".into(),
                modifiers: Some(vec!["ctrl".into()]),
            },
            DesktopAction::KeyDown {
                key: "shift".into(),
            },
            DesktopAction::KeyUp {
                key: "shift".into(),
            },
            DesktopAction::ClickElement {
                element_index: 3,
                button: Some("left".into()),
                double_click: Some(false),
            },
            DesktopAction::FocusWindow {
                title_or_process: "Google Chrome".into(),
            },
        ];
        for item in new_actions {
            let val = serde_json::to_value(&item).unwrap();
            let back: DesktopAction = serde_json::from_value(val).unwrap();
            assert_eq!(back, item);
        }

        let click_el = serde_json::to_value(DesktopAction::ClickElement {
            element_index: 7,
            button: Some("right".into()),
            double_click: Some(true),
        })
        .unwrap();
        assert_eq!(click_el["type"], "clickElement");
        assert_eq!(click_el["elementIndex"], 7);
        assert_eq!(click_el["doubleClick"], true);

        let focus = serde_json::to_value(DesktopAction::FocusWindow {
            title_or_process: "Notepad".into(),
        })
        .unwrap();
        assert_eq!(focus["type"], "focusWindow");
        assert_eq!(focus["titleOrProcess"], "Notepad");
    }

    #[test]
    fn turn_request_and_response_default_new_fields() {
        let json = serde_json::json!({
            "prompt": "Click Search",
            "provider": "groq"
        });
        let req: TurnRequest = serde_json::from_value(json).unwrap();
        assert_eq!(req.prompt, "Click Search");
        assert_eq!(req.provider, ProviderKind::Groq);
        assert_eq!(req.screen_x, None);
        assert_eq!(req.screen_y, None);
        assert_eq!(req.browser_context, None);
        assert!(req.ui_elements.is_empty());
        assert!(req.conversation_history.is_empty());
        assert!(req.open_windows.is_empty());
        assert_eq!(req.step_index, 0);
        assert_eq!(req.max_steps, 0);
        assert!(req.previous_outcomes.is_empty());

        let resp_json = serde_json::json!({
            "id": "1",
            "message": "Done",
            "actions": [],
            "pendingConfirmation": null,
            "providerUsed": "Groq",
            "modelUsed": "meta-llama/llama-4-scout-17b-16e-instruct",
            "localOnly": false
        });
        let resp: TurnResponse = serde_json::from_value(resp_json).unwrap();
        assert_eq!(resp.ground_truth_summary, None);
        assert_eq!(resp.blocked_by_permission, None);
    }

    #[test]
    fn new_ipc_structs_serialize_camel_case() {
        let preview = ScreenContextPreview {
            active_window_title: Some("Docs - Chrome".into()),
            active_process: Some("chrome.exe".into()),
            screen_x: -1920,
            screen_y: 0,
            screen_width: 3840,
            screen_height: 1080,
            browser_context: Some(BrowserContext {
                is_browser: true,
                browser_name: Some("Google Chrome".into()),
                page_title: Some("Docs".into()),
                url: Some("https://example.com".into()),
                interactive_count: 12,
            }),
            ui_element_count: 1,
            top_elements: vec![UiElementInfo {
                index: 0,
                control_type: "Button".into(),
                name: "Submit".into(),
                automation_id: Some("submit-btn".into()),
                value_redacted: None,
                is_password: false,
                enabled: true,
                in_web_content: true,
                actions: vec!["invoke".into()],
                cx: 500,
                cy: 300,
                x: 460,
                y: 280,
                width: 80,
                height: 40,
            }],
            capture_available: true,
            permissions: PermissionReport {
                all_required_granted: false,
                session_id: Some(1),
                integrity_level: "Medium".into(),
                is_elevated: false,
                target_requires_elevation: false,
                target_window_label: None,
                items: vec![PermissionItem {
                    kind: PermissionKind::UiAutomationAndUipi,
                    label: "UI Automation".into(),
                    granted: true,
                    required: true,
                    can_request_in_app: false,
                    settings_uri: None,
                    action_label: None,
                    detail: "OK".into(),
                }],
            },
        };

        let val = serde_json::to_value(&preview).unwrap();
        assert_eq!(val["activeWindowTitle"], "Docs - Chrome");
        assert_eq!(val["screenX"], -1920);
        assert_eq!(val["browserContext"]["interactiveCount"], 12);
        assert_eq!(val["topElements"][0]["inWebContent"], true);
        assert_eq!(val["permissions"]["items"][0]["kind"], "uiAutomationAndUipi");

        let back: ScreenContextPreview = serde_json::from_value(val).unwrap();
        assert_eq!(back, preview);

        let mouse = MouseMonitorState {
            x: 100,
            y: 200,
            left_down: true,
            right_down: false,
            middle_down: false,
            ai_controlling: false,
            user_override_active: true,
            pause_reason: Some("User moved mouse".into()),
            last_user_event_ms: 123456,
        };
        let mouse_val = serde_json::to_value(&mouse).unwrap();
        assert_eq!(mouse_val["userOverrideActive"], true);
        assert_eq!(mouse_val["lastUserEventMs"], 123456);
    }
}
