use std::path::PathBuf;
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use image::GenericImageView;
use rusqlite::Connection;
use serde_json::Value;
use uuid::Uuid;

use windive_core::{
    build_decision_prompt, format_ui_tree_for_prompt, model_supports_vision, parse_step_decision,
    ActionOutcome, BrowserContext, CoordinateMapper, DesktopAction, LocalIntent, MemoryEntry,
    MemoryStore, MouseMonitorState, PermissionKind, PermissionReport, ProviderKind, RiskLevel,
    SafetyContext, SafetyPolicy, SafetyPrivacyConfig, ScreenContextPreview, SttMode, TurnRequest,
    TurnResponse, UiElementInfo, WinDiveConfig,
};
use windive_providers::{
    build_anthropic_payload, build_gemini_payload, build_grounded_user_prompt,
    build_openai_compat_payload, summarize_ground_truth,
};
use windive_windows::{
    inspect_permissions, minimum_jerk, to_virtualdesk_absolute, MouseMonitor, ScreenCapture,
    WINDIVE_SYNTHETIC_EXTRA_INFO,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TempDataDirGuard {
    path: PathBuf,
    prev_env: Option<std::ffi::OsString>,
}

impl TempDataDirGuard {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("create isolated WINDIVE_DATA_DIR");
        let prev_env = std::env::var_os("WINDIVE_DATA_DIR");
        std::env::set_var("WINDIVE_DATA_DIR", &path);
        Self { path, prev_env }
    }
}

impl Drop for TempDataDirGuard {
    fn drop(&mut self) {
        match &self.prev_env {
            Some(v) => std::env::set_var("WINDIVE_DATA_DIR", v),
            None => std::env::remove_var("WINDIVE_DATA_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

const LEGACY_V3_CONFIG_JSON: &str = r#"{
  "autonomyMode": "auto",
  "general": {
    "defaultExecutionMode": "drive",
    "autonomyMode": "auto",
    "invokeHotkey": "Ctrl+Alt+Space",
    "emergencyStopHotkey": "Escx2",
    "pushToTalkHotkey": "Alt+V",
    "voiceActivationEnabled": true,
    "microphoneDevice": "auto",
    "sttModel": "gemini:gemini-transcribe-1",
    "ttsMode": "windows",
    "vadSensitivity": 68
  },
  "providers": {
    "groq": {
      "apiKey": "gsk_should_be_scrubbed_on_save",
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
fn isolated_data_dir_reconciles_legacy_config_and_preserves_30_memory_rows() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = TempDataDirGuard::new("windive_accept_data");

    // Seed isolated config.json and 30-row memory.db matching real V3 data shape.
    let cfg_path = dir.path.join("config.json");
    std::fs::write(&cfg_path, LEGACY_V3_CONFIG_JSON).unwrap();

    let db_path = dir.path.join("memory.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE turns (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                prompt TEXT NOT NULL,
                response TEXT NOT NULL,
                provider TEXT NOT NULL
            );",
        )
        .unwrap();
        for i in 1..=30 {
            conn.execute(
                "INSERT INTO turns (id, timestamp, prompt, response, provider) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    format!("seed-{i:02}"),
                    format!("2026-12-16T12:{i:02}:00Z"),
                    format!("Seed question {i}"),
                    format!("Seed grounded reply {i}"),
                    "Groq"
                ],
            )
            .unwrap();
        }
    }

    // 1. Config load & reconciliation invariants
    let cfg = WinDiveConfig::load_or_default().expect("load isolated config");
    let reconciled = cfg.reconcile_legacy_defaults();
    assert_eq!(reconciled.active_provider, ProviderKind::Groq);
    assert!(
        model_supports_vision(ProviderKind::Groq, &reconciled.active_model),
        "legacy text-only Groq model must reconcile to a vision-capable model, got {}",
        reconciled.active_model
    );
    assert_eq!(
        reconciled.active_model,
        "meta-llama/llama-4-scout-17b-16e-instruct"
    );
    assert!(
        cfg.effective_share_screen(true),
        "uiaFirstZeroScreenshot: true must never suppress R1 screen capture"
    );
    assert!(cfg.effective_share_screen(false));
    assert_ne!(
        reconciled.stt_mode,
        SttMode::LocalCli,
        "legacy gemini:gemini-transcribe-1 must not fall into broken LocalCli mode"
    );
    assert!(!reconciled.stt_model.contains("gemini-transcribe-1"));

    // Save non-destructively and verify legacy keys preserved & plaintext key scrubbed
    cfg.save_default().expect("save reconciled config");
    let saved_raw = std::fs::read_to_string(&cfg_path).unwrap();
    let saved_json: Value = serde_json::from_str(&saved_raw).unwrap();
    assert_eq!(
        saved_json["providers"]["groq"]["model"],
        "openai/gpt-oss-20b"
    );
    assert_eq!(saved_json["providers"]["groq"]["apiKey"], "");
    assert_eq!(saved_json["general"]["invokeHotkey"], "Ctrl+Alt+Space");
    assert_eq!(
        saved_json["safetyPrivacy"]["uiaFirstZeroScreenshot"],
        true
    );

    // 2. MemoryStore preserves all 30 seeded rows + appends cleanly
    let store = MemoryStore::open_default().expect("open isolated memory.db");
    let initial = store.recent_turns(50).unwrap();
    assert_eq!(initial.len(), 30);

    let added = store
        .add_turn("What is on my screen?", "Edge test page is open.", "Groq")
        .unwrap();
    let after = store.recent_turns(50).unwrap();
    assert_eq!(after.len(), 31);
    assert_eq!(after[0].id, added.id);
    assert!(after.iter().any(|e| e.id == "seed-01"));
    assert!(after.iter().any(|e| e.id == "seed-30"));
}

#[test]
fn coordinate_mapper_handles_primary_and_negative_virtual_origins() {
    let cases = [
        // (ix, iy, img_w, img_h, scr_x, scr_y, scr_w, scr_h, expected_sx, expected_sy)
        (0, 0, 1600, 900, 0, 0, 3200, 1800, 0, 0),
        (800, 450, 1600, 900, 0, 0, 3200, 1800, 1600, 900),
        (1599, 899, 1600, 900, 0, 0, 3200, 1800, 3198, 1798),
        // Secondary monitor to the left (-1920, -200)
        (0, 0, 1600, 600, -1920, -200, 3840, 1440, -1920, -200),
        (800, 300, 1600, 600, -1920, -200, 3840, 1440, 0, 520),
        (2000, 900, 1600, 600, -1920, -200, 3840, 1440, 1919, 1239),
    ];

    for (ix, iy, iw, ih, sx0, sy0, sw, sh, exp_sx, exp_sy) in cases {
        let (sx, sy) =
            CoordinateMapper::image_to_screen_with_origin(ix, iy, iw, ih, sx0, sy0, sw, sh);
        assert_eq!((sx, sy), (exp_sx, exp_sy));

        // Round-trip back to image space within 1px quantization tolerance
        if ix < iw && iy < ih {
            let (rix, riy) =
                CoordinateMapper::screen_to_image_with_origin(sx, sy, sx0, sy0, sw, sh, iw, ih);
            assert!(
                (rix - ix).abs() <= 1 && (riy - iy).abs() <= 1,
                "round-trip mismatch for ({ix},{iy}) -> ({sx},{sy}) -> ({rix},{riy})"
            );
        }
    }
}

#[test]
fn desktop_action_and_ipc_models_match_frontend_camel_case_contract() {
    let actions = vec![
        DesktopAction::Respond {
            text: "Edge is showing the WinDive test page.".to_string(),
        },
        DesktopAction::Move { x: 120, y: 240 },
        DesktopAction::Click {
            x: 300,
            y: 400,
            button: Some("right".to_string()),
            double_click: Some(false),
        },
        DesktopAction::ClickElement {
            element_index: 4,
            button: Some("left".to_string()),
            double_click: Some(false),
        },
        DesktopAction::FocusWindow {
            title_or_process: "msedge.exe".to_string(),
        },
        DesktopAction::PressKey {
            key: "Enter".to_string(),
            modifiers: Some(vec!["ctrl".to_string()]),
        },
        DesktopAction::KeyDown {
            key: "shift".to_string(),
        },
        DesktopAction::KeyUp {
            key: "shift".to_string(),
        },
    ];

    for action in &actions {
        let v = serde_json::to_value(action).unwrap();
        assert!(v.get("type").is_some(), "missing type tag on {v}");
        let rt: DesktopAction = serde_json::from_value(v).unwrap();
        assert_eq!(&rt, action);
    }

    let click_el_json = serde_json::to_value(&actions[3]).unwrap();
    assert_eq!(click_el_json["type"], "clickElement");
    assert_eq!(click_el_json["elementIndex"], 4);

    let mouse_state = MouseMonitorState {
        x: 500,
        y: 300,
        left_down: false,
        right_down: false,
        middle_down: false,
        ai_controlling: true,
        user_override_active: false,
        pause_reason: None,
        last_user_event_ms: 123456,
    };
    let ms_json = serde_json::to_value(&mouse_state).unwrap();
    assert!(ms_json.get("aiControlling").is_some());
    assert!(ms_json.get("userOverrideActive").is_some());

    let preview = ScreenContextPreview {
        active_window_title: Some("WinDive E2E Test".to_string()),
        active_process: Some("msedge.exe".to_string()),
        screen_x: 0,
        screen_y: 0,
        screen_width: 1920,
        screen_height: 1080,
        browser_context: Some(BrowserContext {
            is_browser: true,
            browser_name: Some("Microsoft Edge".to_string()),
            page_title: Some("WinDive E2E Test".to_string()),
            url: Some("http://127.0.0.1:8080/".to_string()),
            interactive_count: 3,
        }),
        ui_element_count: 1,
        top_elements: vec![UiElementInfo {
            index: 0,
            control_type: "Button".to_string(),
            name: "Submit".to_string(),
            enabled: true,
            in_web_content: true,
            actions: vec!["invoke".to_string()],
            cx: 400,
            cy: 300,
            x: 350,
            y: 280,
            width: 100,
            height: 40,
            ..Default::default()
        }],
        capture_available: true,
        permissions: PermissionReport::default(),
    };
    let prev_json = serde_json::to_value(&preview).unwrap();
    assert_eq!(prev_json["browserContext"]["isBrowser"], true);
    assert_eq!(prev_json["uiElementCount"], 1);
    assert_eq!(prev_json["captureAvailable"], true);

    let turn_resp = TurnResponse {
        id: "t-1".to_string(),
        message: "I see the Submit button.".to_string(),
        actions: vec![],
        pending_confirmation: None,
        provider_used: "Groq".to_string(),
        model_used: "meta-llama/llama-4-scout-17b-16e-instruct".to_string(),
        local_only: false,
        ground_truth_summary: Some("Window: \"WinDive E2E Test\"".to_string()),
        blocked_by_permission: None,
    };
    let resp_json = serde_json::to_value(&turn_resp).unwrap();
    assert!(resp_json.get("groundTruthSummary").is_some());
}

#[test]
fn safety_policy_enforces_blocked_apps_sensitive_elements_and_destructive_keys() {
    let privacy = SafetyPrivacyConfig::default();

    // Blocked apps (case-insensitive & with/without .exe) refuse input actions
    for proc_name in ["1Password.exe", "bitwarden.exe", "KeePassXC", "WindowsSecurity.exe"] {
        let ctx = SafetyContext {
            active_process: Some(proc_name.to_string()),
            target_element: None,
            safety_privacy: &privacy,
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&DesktopAction::Click {
                x: 10,
                y: 10,
                button: None,
                double_click: None,
            }, &ctx),
            RiskLevel::RequiresConfirmation,
            "blocked app {proc_name} must require confirmation/block"
        );
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&DesktopAction::TypeText {
                text: "hello".to_string(),
            }, &ctx),
            RiskLevel::RequiresConfirmation
        );
        // Read-only Respond & ClearAnnotations remain Safe
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&DesktopAction::Respond {
                text: "Blocked app visible.".to_string(),
            }, &ctx),
            RiskLevel::Safe
        );
    }

    // Sensitive ClickElement labels require confirmation when enabled
    let normal_ctx_delete = SafetyContext {
        active_process: Some("msedge.exe".to_string()),
        target_element: Some(UiElementInfo {
            index: 2,
            control_type: "Button".to_string(),
            name: "Delete Account".to_string(),
            enabled: true,
            ..Default::default()
        }),
        safety_privacy: &privacy,
    };
    assert_eq!(
        SafetyPolicy::evaluate_with_context(
            &DesktopAction::ClickElement {
                element_index: 2,
                button: None,
                double_click: None,
            },
            &normal_ctx_delete,
        ),
        RiskLevel::RequiresConfirmation
    );

    let normal_ctx_safe = SafetyContext {
        active_process: Some("msedge.exe".to_string()),
        target_element: Some(UiElementInfo {
            index: 1,
            control_type: "Button".to_string(),
            name: "Click Me Target".to_string(),
            enabled: true,
            ..Default::default()
        }),
        safety_privacy: &privacy,
    };
    assert_eq!(
        SafetyPolicy::evaluate_with_context(
            &DesktopAction::ClickElement {
                element_index: 1,
                button: None,
                double_click: None,
            },
            &normal_ctx_safe,
        ),
        RiskLevel::Safe
    );

    // PressKey / KeyDown destructive combos
    assert_eq!(
        SafetyPolicy::evaluate(&DesktopAction::PressKey {
            key: "F4".to_string(),
            modifiers: Some(vec!["alt".to_string()]),
        }),
        RiskLevel::RequiresConfirmation
    );
    assert_eq!(
        SafetyPolicy::evaluate(&DesktopAction::KeyDown {
            key: "lwin".to_string(),
        }),
        RiskLevel::RequiresConfirmation
    );
    assert_eq!(
        SafetyPolicy::evaluate(&DesktopAction::PressKey {
            key: "Enter".to_string(),
            modifiers: Some(vec!["ctrl".to_string()]),
        }),
        RiskLevel::Safe
    );
}

#[test]
fn grounded_qa_prompt_and_provider_payloads_redact_passwords_and_preserve_replies() {
    // Screen Q&A must never be hijacked by LocalIntent
    for qa_prompt in [
        "What is on my screen?",
        "what happened on the screen",
        "which button should I click to continue?",
        "find out what is in the browser",
        "describe the current window",
    ] {
        assert!(
            LocalIntent::parse(qa_prompt).is_none(),
            "LocalIntent must not intercept Q&A query: {qa_prompt}"
        );
    }

    let req = TurnRequest {
        prompt: "What is on my screen and which button should I click?".to_string(),
        provider: ProviderKind::Groq,
        model: Some("meta-llama/llama-4-scout-17b-16e-instruct".to_string()),
        share_screen: true,
        screenshot_base64: Some("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".to_string()),
        active_window_title: Some("WinDive E2E Test Page - Microsoft Edge".to_string()),
        active_process: Some("msedge.exe".to_string()),
        screen_x: Some(-1920),
        screen_y: Some(0),
        screen_width: Some(3840),
        screen_height: Some(1080),
        image_width: Some(1600),
        image_height: Some(450),
        browser_context: Some(BrowserContext {
            is_browser: true,
            browser_name: Some("Microsoft Edge".to_string()),
            page_title: Some("WinDive E2E Test Page".to_string()),
            url: Some("http://127.0.0.1:9999/test".to_string()),
            interactive_count: 2,
        }),
        ui_elements: vec![
            UiElementInfo {
                index: 0,
                control_type: "Button".to_string(),
                name: "Click Me Target".to_string(),
                enabled: true,
                in_web_content: true,
                actions: vec!["invoke".to_string()],
                cx: 0,
                cy: 540,
                x: -60,
                y: 520,
                width: 120,
                height: 40,
                ..Default::default()
            },
            UiElementInfo {
                index: 1,
                control_type: "Edit".to_string(),
                name: "Password".to_string(),
                value_redacted: Some("SuperSecret123!".to_string()),
                is_password: true,
                enabled: true,
                in_web_content: true,
                cx: 100,
                cy: 600,
                x: 0,
                y: 580,
                width: 200,
                height: 32,
                ..Default::default()
            },
        ],
        conversation_history: vec![MemoryEntry {
            id: "h1".to_string(),
            timestamp: "2026-12-16T10:00:00Z".to_string(),
            prompt: "Open Edge".to_string(),
            response: "Opened Microsoft Edge.".to_string(),
            provider: "Groq".to_string(),
        }],
        previous_outcomes: vec![ActionOutcome {
            action_label: "FocusWindow(msedge.exe)".to_string(),
            succeeded: true,
            detail: "Focused Edge".to_string(),
        }],
        ..Default::default()
    };

    let sys = build_decision_prompt(&req);
    assert!(sys.contains("Browser context:"));
    assert!(sys.contains("Click Me Target"));
    assert!(sys.contains("[password]"));
    assert!(
        !sys.contains("SuperSecret123!"),
        "password value leaked into decision prompt!"
    );

    let mapped_tree = format_ui_tree_for_prompt(&req).unwrap();
    // (-1920..1920) -> 0..1600 so physical x=0 maps to image x=800
    assert!(
        mapped_tree.contains("@(800, 225)"),
        "expected UI element mapped to image space @(800, 225), got:\n{mapped_tree}"
    );

    // Multimodal payloads across OpenAI-compat, Anthropic, Gemini
    let clean_b64 = req.screenshot_base64.as_deref();
    let (oa_payload, sent_mm) = build_openai_compat_payload(
        &req,
        "meta-llama/llama-4-scout-17b-16e-instruct",
        &sys,
        clean_b64,
        true,
    );
    assert!(sent_mm);
    let oa_str = oa_payload.to_string();
    assert!(oa_str.contains("image_url"));
    assert!(oa_str.contains("WinDive E2E Test Page"));
    assert!(!oa_str.contains("SuperSecret123!"));

    // Text-only fallback must strip image and emit honest vision note
    let (text_only_payload, sent_mm_text) =
        build_openai_compat_payload(&req, "openai/gpt-oss-20b", &sys, clean_b64, false);
    assert!(!sent_mm_text);
    let to_str = text_only_payload.to_string();
    assert!(!to_str.contains("image_url"));
    assert!(to_str.contains("text-only"));

    let anth = build_anthropic_payload(&req, "claude-sonnet-5-5", &sys, clean_b64, true);
    assert!(anth.to_string().contains("\"type\":\"image\""));

    let gem = build_gemini_payload(&req, "gemini-3.8-flash", &sys, clean_b64, true);
    assert!(gem.to_string().contains("inline_data"));

    let gt = summarize_ground_truth(&req).unwrap();
    assert!(gt.contains("Microsoft Edge"));
    assert!(gt.contains("UIA: 2 elements"));

    // Verify grounded user prompt includes context
    let user_msg = build_grounded_user_prompt(&req, "meta-llama/llama-4-scout-17b-16e-instruct", false);
    assert!(user_msg.contains("http://127.0.0.1:9999/test"));

    // Verify Respond action JSON parsing
    let parsed = parse_step_decision(
        r#"{"statusLabel":"Answered","message":"","actions":[{"type":"respond","text":"You are viewing the WinDive E2E Test Page in Microsoft Edge with a 'Click Me Target' button."}],"needsVerification":false,"done":true}"#,
    );
    assert_eq!(parsed.actions.len(), 1);
    match &parsed.actions[0] {
        DesktopAction::Respond { text } => {
            assert!(text.contains("Click Me Target"));
        }
        other => panic!("expected Respond, got {other:?}"),
    }
}

#[test]
fn windows_permissions_capture_and_input_primitives_are_valid() {
    let unconsented = inspect_permissions(false, None);
    assert_eq!(unconsented.items.len(), 5);
    assert!(
        !unconsented.all_required_granted,
        "computerUseConsent=false must never be bypassed"
    );

    let consented = inspect_permissions(true, None);
    let kinds: Vec<PermissionKind> = consented.items.iter().map(|i| i.kind).collect();
    assert!(kinds.contains(&PermissionKind::InteractiveSession));
    assert!(kinds.contains(&PermissionKind::ScreenCapture));
    assert!(kinds.contains(&PermissionKind::Microphone));
    assert!(kinds.contains(&PermissionKind::UiAutomationAndUipi));
    assert!(kinds.contains(&PermissionKind::ComputerUseConsent));

    // Verify valid Windows Settings URIs (never invalid ms-settings:privacy-graphics)
    for item in &consented.items {
        if let Some(uri) = item.settings_uri.as_deref() {
            assert_ne!(uri, "ms-settings:privacy-graphics");
            assert!(uri.starts_with("ms-settings:"));
        }
    }

    let session_item = consented
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::InteractiveSession)
        .unwrap();
    if session_item.granted {
        assert!(consented.session_id.unwrap_or(0) > 0);
    }

    // Screen capture produces a valid non-black PNG in interactive desktop sessions
    let capture = ScreenCapture::capture_virtual_screen_base64().expect("capture virtual screen");
    assert!(capture.width > 0 && capture.height > 0);
    assert!(capture.image_width > 0 && capture.image_height > 0);
    let png_bytes = BASE64_STANDARD
        .decode(&capture.base64_png)
        .expect("decode PNG base64");
    assert!(png_bytes.starts_with(b"\x89PNG"));
    let img = image::load_from_memory(&png_bytes).expect("parse captured PNG");
    let (w, h) = img.dimensions();
    assert_eq!(w as i32, capture.image_width);
    assert_eq!(h as i32, capture.image_height);

    // Input math & synthetic tag
    assert_ne!(WINDIVE_SYNTHETIC_EXTRA_INFO, 0);
    assert_eq!(minimum_jerk(0.0), 0.0);
    assert_eq!(minimum_jerk(1.0), 1.0);
    assert!(minimum_jerk(0.5) > 0.49 && minimum_jerk(0.5) < 0.51);
    assert_eq!(
        to_virtualdesk_absolute(-1920, 0, -1920, 0, 3840, 1080),
        (0, 0)
    );
    assert_eq!(
        to_virtualdesk_absolute(1919, 1079, -1920, 0, 3840, 1080),
        (65535, 65535)
    );

    // MouseMonitor lifecycle check (start/stop cleanly)
    let monitor = MouseMonitor::new();
    monitor.start().expect("start WH_MOUSE_LL monitor");
    let snap = monitor.snapshot();
    assert!(!snap.user_override_active);
    monitor.stop();
}
