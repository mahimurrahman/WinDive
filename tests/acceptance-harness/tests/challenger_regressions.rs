use std::sync::Arc;
use std::thread;

use serde_json::Value;
use uuid::Uuid;

use windive_core::{
    build_decision_prompt, format_ui_tree_for_prompt, parse_step_decision, CoordinateMapper,
    DesktopAction, LocalIntent, MemoryStore, ProviderKind, RiskLevel, SafetyContext, SafetyPolicy,
    SafetyPrivacyConfig, TurnRequest, UiElementInfo, WinDiveConfig,
};
use windive_windows::{to_virtualdesk_absolute, HeldInputGuard, InputController};

#[test]
fn blocked_apps_policy_blocks_open_app_and_focus_window_targeting_blocked_app() {
    let safety_privacy = SafetyPrivacyConfig::default();
    let normal_ctx = SafetyContext {
        active_process: Some("notepad.exe".to_string()),
        target_element: None,
        safety_privacy: &safety_privacy,
    };

    // Launching or focusing a blocked password manager while another app is active
    // must NOT be classified as Safe.
    let open_blocked = DesktopAction::OpenApp {
        name: "1Password".to_string(),
    };
    assert_eq!(
        SafetyPolicy::evaluate_with_context(&open_blocked, &normal_ctx),
        RiskLevel::RequiresConfirmation,
        "OpenApp targeting blocked app 1Password must be gated by blockedApps policy"
    );

    let focus_blocked = DesktopAction::FocusWindow {
        title_or_process: "Bitwarden.exe".to_string(),
    };
    assert_eq!(
        SafetyPolicy::evaluate_with_context(&focus_blocked, &normal_ctx),
        RiskLevel::RequiresConfirmation,
        "FocusWindow targeting blocked app Bitwarden.exe must be gated by blockedApps policy"
    );

    let focus_blocked_no_ext = DesktopAction::FocusWindow {
        title_or_process: "KeePassXC".to_string(),
    };
    assert_eq!(
        SafetyPolicy::evaluate_with_context(&focus_blocked_no_ext, &normal_ctx),
        RiskLevel::RequiresConfirmation,
        "FocusWindow targeting blocked app KeePassXC must be gated by blockedApps policy"
    );
}

#[test]
fn safety_policy_catches_left_right_and_alias_modifier_destructive_combos() {
    let destructive_actions = [
        DesktopAction::PressKey {
            key: "f4".to_string(),
            modifiers: Some(vec!["lalt".to_string()]),
        },
        DesktopAction::PressKey {
            key: "f4".to_string(),
            modifiers: Some(vec!["ralt".to_string()]),
        },
        DesktopAction::PressKey {
            key: "l".to_string(),
            modifiers: Some(vec!["lwin".to_string()]),
        },
        DesktopAction::PressKey {
            key: "l".to_string(),
            modifiers: Some(vec!["rwin".to_string()]),
        },
        DesktopAction::PressKey {
            key: "l".to_string(),
            modifiers: Some(vec!["windows".to_string()]),
        },
        DesktopAction::Shortcut {
            keys: vec!["lctrl".into(), "lalt".into(), "delete".into()],
        },
        DesktopAction::Shortcut {
            keys: vec!["control".into(), "shift".into(), "del".into()],
        },
    ];

    for action in &destructive_actions {
        assert_eq!(
            SafetyPolicy::evaluate(action),
            RiskLevel::RequiresConfirmation,
            "Destructive combo alias must require confirmation: {action:?}"
        );
    }
}

#[test]
fn config_load_handles_utf8_bom_and_partial_legacy_edge_cases() {
    let dir = std::env::temp_dir().join(format!("windive_bom_test_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    // Windows PowerShell / Notepad UTF-8 BOM + partial legacy JSON
    let bom_path = dir.join("config_bom.json");
    let bom_json = "\u{feff}{\n  \"autonomyMode\": \"manual\",\n  \"safetyPrivacy\": {\n    \"blockedApps\": [\"1Password.exe\", \"CustomVault.exe\"]\n  }\n}";
    std::fs::write(&bom_path, bom_json).unwrap();

    let loaded = WinDiveConfig::load_from(&bom_path)
        .expect("WinDiveConfig::load_from must handle UTF-8 BOM-prefixed config.json");
    assert_eq!(loaded.autonomy_mode, "manual");
    assert_eq!(
        loaded.safety_privacy.blocked_apps,
        vec!["1Password.exe", "CustomVault.exe"]
    );

    // Empty / whitespace-only config.json still returns default cleanly
    let empty_path = dir.join("config_empty.json");
    std::fs::write(&empty_path, "   \r\n  ").unwrap();
    let empty_loaded = WinDiveConfig::load_from(&empty_path).unwrap();
    assert!(empty_loaded.share_screen);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ui_tree_text_remapper_handles_at_paren_in_element_name() {
    let req = TurnRequest {
        screen_x: Some(0),
        screen_y: Some(0),
        screen_width: Some(1920),
        screen_height: Some(1080),
        image_width: Some(960),
        image_height: Some(540),
        ui_tree: Some("- [0] [Button] \"Send @(work)\" @(960, 540) [80x32]".to_string()),
        ..Default::default()
    };

    let formatted = format_ui_tree_for_prompt(&req).unwrap();
    assert_eq!(
        formatted,
        "- [0] [Button] \"Send @(work)\" @(480, 270) [80x32]"
    );
}

#[test]
fn multi_monitor_negative_origins_and_boundary_dimensions_never_panic_or_drift() {
    // Monitor above & left of primary: (-2560, -1440) to (1920, 1080) => 4480 x 2520
    let (vx, vy, vw, vh) = (-2560, -1440, 4480, 2520);
    assert_eq!(to_virtualdesk_absolute(vx, vy, vx, vy, vw, vh), (0, 0));
    assert_eq!(
        to_virtualdesk_absolute(vx + vw - 1, vy + vh - 1, vx, vy, vw, vh),
        (65535, 65535)
    );
    // Out-of-bounds clamping
    assert_eq!(
        to_virtualdesk_absolute(vx - 500, vy - 500, vx, vy, vw, vh),
        (0, 0)
    );
    assert_eq!(
        to_virtualdesk_absolute(vx + vw + 500, vy + vh + 500, vx, vy, vw, vh),
        (65535, 65535)
    );
    // Degenerate 1x1 and 0x0 virtual bounds must never divide by zero
    assert_eq!(to_virtualdesk_absolute(0, 0, 0, 0, 1, 1), (0, 0));
    assert_eq!(to_virtualdesk_absolute(10, 10, 0, 0, 0, 0), (65535, 65535));

    // CoordinateMapper boundary symmetry
    assert_eq!(
        CoordinateMapper::image_to_screen_with_origin(0, 0, 1600, 900, vx, vy, vw, vh),
        (vx, vy)
    );
    assert_eq!(
        CoordinateMapper::screen_to_image_with_origin(vx, vy, vx, vy, vw, vh, 1600, 900),
        (0, 0)
    );
    assert_eq!(
        CoordinateMapper::image_to_screen_with_origin(-999, -999, 1600, 900, vx, vy, vw, vh),
        (vx, vy)
    );
}

#[test]
fn password_redaction_and_qa_intent_boundaries_hold_on_adversarial_inputs() {
    // Even if AutomationId or Value contains secrets when is_password == true, prompt must redact
    let req = TurnRequest {
        prompt: "What is on my screen?".to_string(),
        provider: ProviderKind::Groq,
        share_screen: true,
        screen_x: Some(-1920),
        screen_y: Some(0),
        screen_width: Some(3840),
        screen_height: Some(1080),
        image_width: Some(1600),
        image_height: Some(450),
        ui_elements: vec![UiElementInfo {
            index: 0,
            control_type: "Edit".to_string(),
            name: "ActualSecretIfMisplaced".to_string(),
            automation_id: Some("pwdField".to_string()),
            value_redacted: Some("Hunter2Secret!".to_string()),
            is_password: true,
            enabled: true,
            in_web_content: true,
            cx: 100,
            cy: 200,
            x: 50,
            y: 180,
            width: 100,
            height: 40,
            actions: vec!["set_value".to_string()],
        }],
        ..Default::default()
    };

    let sys = build_decision_prompt(&req);
    assert!(sys.contains("[password]"));
    assert!(sys.contains("[REDACTED]"));
    assert!(!sys.contains("Hunter2Secret!"));
    assert!(!sys.contains("ActualSecretIfMisplaced"));

    // HeldInputGuard drop with nothing held must be a safe no-op
    {
        let _guard = HeldInputGuard;
        assert!(InputController::release_all_held_inputs().is_ok());
    }

    // Q&A queries that look close to local intents must NOT trigger LocalIntent
    for qa in [
        "what is on screen",
        "check what is on the screen",
        "open chrome and check what is visible on screen",
        "find out what happened on this page",
    ] {
        assert!(
            LocalIntent::parse(qa).is_none(),
            "Q&A query unexpectedly intercepted by LocalIntent: {qa}"
        );
    }

    // Malformed / oversized / fence-wrapped JSON must parse gracefully without panic
    let parsed = parse_step_decision(
        "Here is my answer:\n```json\n{\"statusLabel\":\"Done\",\"actions\":[{\"type\":\"respond\",\"text\":\"You are looking at Notepad.\"}],\"done\":true}\n```\nTrailing {not json}",
    );
    assert_eq!(parsed.actions.len(), 1);
    assert!(matches!(
        &parsed.actions[0],
        DesktopAction::Respond { text } if text.contains("Notepad")
    ));
}

#[test]
fn memory_store_handles_concurrent_reads_and_writes_without_data_loss() {
    let dir = std::env::temp_dir().join(format!("windive_mem_stress_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("memory.db");

    let store = Arc::new(MemoryStore::open_at(&db_path).unwrap());
    let mut handles = Vec::new();
    for t in 0..4 {
        let s = Arc::clone(&store);
        handles.push(thread::spawn(move || {
            for i in 0..15 {
                s.add_turn(
                    &format!("thread {t} prompt {i}"),
                    &format!("thread {t} response {i}"),
                    "Groq",
                )
                .unwrap();
                let _ = s.recent_turns(10).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let all = store.recent_turns(100).unwrap();
    assert_eq!(all.len(), 60);
    let hits = store.search("thread 2 prompt 14", 10).unwrap();
    assert_eq!(hits.len(), 1);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_serde_fields_in_legacy_config_roundtrip_without_dropping_keys() {
    let dir = std::env::temp_dir().join(format!("windive_extra_cfg_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("config.json");
    let raw = r#"{
  "autonomyMode": "auto",
  "customTopLevel": { "nested": [1, 2, 3] },
  "general": {
    "sttModel": "gemini:gemini-transcribe-1",
    "futureFlag": true
  },
  "providers": {
    "groq": {
      "apiKey": "gsk_leak_check",
      "model": "openai/gpt-oss-20b"
    }
  }
}"#;
    std::fs::write(&cfg_path, raw).unwrap();

    let cfg = WinDiveConfig::load_from(&cfg_path).unwrap();
    cfg.save_to(&cfg_path).unwrap();
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(after["customTopLevel"]["nested"][1], 2);
    assert_eq!(after["general"]["futureFlag"], true);
    assert_eq!(after["providers"]["groq"]["apiKey"], "");
    assert_eq!(after["providers"]["groq"]["model"], "openai/gpt-oss-20b");

    let _ = std::fs::remove_dir_all(&dir);
}
