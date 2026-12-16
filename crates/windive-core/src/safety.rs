use crate::config::SafetyPrivacyConfig;
use crate::models::{DesktopAction, RiskLevel, UiElementInfo};

/// Contextual information used by [`SafetyPolicy::evaluate_with_context`].
#[derive(Debug, Clone)]
pub struct SafetyContext<'a> {
    pub active_process: Option<String>,
    pub target_element: Option<UiElementInfo>,
    pub safety_privacy: &'a SafetyPrivacyConfig,
}

/// Evaluates whether a [`DesktopAction`] is safe to execute automatically or
/// requires explicit user confirmation.
pub struct SafetyPolicy;

impl SafetyPolicy {
    const DESTRUCTIVE_TEXT_KEYWORDS: &'static [&'static str] = &[
        "rm -rf",
        "rm -fr",
        "del /f",
        "del /s",
        "rmdir /s",
        "format ",
        "remove-item -recurse",
        "shutdown",
        "restart-computer",
        "drop table",
        "drop database",
        "truncate table",
        "delete from",
    ];

    const SENSITIVE_URL_KEYWORDS: &'static [&'static str] = &[
        "checkout",
        "payment",
        "paypal",
        "stripe.com/pay",
        "billing",
        "purchase",
        "order/confirm",
    ];

    /// Classify the risk level of a single action.
    pub fn evaluate(action: &DesktopAction) -> RiskLevel {
        match action {
            DesktopAction::OpenUrl { url } => {
                let lower = url.trim().to_ascii_lowercase();
                if lower.starts_with("mailto:")
                    || Self::SENSITIVE_URL_KEYWORDS
                        .iter()
                        .any(|kw| lower.contains(kw))
                {
                    RiskLevel::RequiresConfirmation
                } else {
                    RiskLevel::Safe
                }
            }
            DesktopAction::TypeText { text } => {
                let lower = text.to_ascii_lowercase();
                if Self::DESTRUCTIVE_TEXT_KEYWORDS
                    .iter()
                    .any(|kw| lower.contains(kw))
                {
                    RiskLevel::RequiresConfirmation
                } else {
                    RiskLevel::Safe
                }
            }
            DesktopAction::Shortcut { keys } => {
                if Self::is_destructive_shortcut(keys) {
                    RiskLevel::RequiresConfirmation
                } else {
                    RiskLevel::Safe
                }
            }
            DesktopAction::PressKey { key, modifiers } => {
                let mut combined = modifiers.clone().unwrap_or_default();
                combined.push(key.clone());
                if Self::is_destructive_shortcut(&combined) {
                    RiskLevel::RequiresConfirmation
                } else {
                    RiskLevel::Safe
                }
            }
            DesktopAction::KeyDown { key } => {
                if normalize_key_alias(key) == "win" {
                    RiskLevel::RequiresConfirmation
                } else {
                    RiskLevel::Safe
                }
            }
            DesktopAction::Respond { .. }
            | DesktopAction::OpenApp { .. }
            | DesktopAction::Click { .. }
            | DesktopAction::ClickElement { .. }
            | DesktopAction::Scroll { .. }
            | DesktopAction::Move { .. }
            | DesktopAction::Drag { .. }
            | DesktopAction::Wait { .. }
            | DesktopAction::KeyUp { .. }
            | DesktopAction::FocusWindow { .. }
            | DesktopAction::Annotate { .. }
            | DesktopAction::ClearAnnotations => RiskLevel::Safe,
        }
    }

    /// Returns `true` if `active_process` matches any entry in `safety_privacy.blocked_apps`
    /// (case-insensitive basename comparison).
    pub fn is_blocked_app(
        active_process: Option<&str>,
        safety_privacy: &SafetyPrivacyConfig,
    ) -> bool {
        let Some(proc_raw) = active_process.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let proc_base = basename_lower(proc_raw);
        let proc_stem = proc_base.strip_suffix(".exe").unwrap_or(&proc_base);

        safety_privacy.blocked_apps.iter().any(|blocked| {
            let b_base = basename_lower(blocked.trim());
            if b_base.is_empty() {
                return false;
            }
            let b_stem = b_base.strip_suffix(".exe").unwrap_or(&b_base);
            proc_base == b_base || (!proc_stem.is_empty() && proc_stem == b_stem)
        })
    }

    /// Evaluate an action with runtime window/element/privacy context.
    pub fn evaluate_with_context(
        action: &DesktopAction,
        context: &SafetyContext<'_>,
    ) -> RiskLevel {
        if Self::is_blocked_app(context.active_process.as_deref(), context.safety_privacy)
            && !matches!(
                action,
                DesktopAction::Respond { .. }
                    | DesktopAction::ClearAnnotations
                    | DesktopAction::KeyUp { .. }
            )
        {
            return RiskLevel::RequiresConfirmation;
        }

        if Self::blocked_target_for_action(action, context.safety_privacy).is_some() {
            return RiskLevel::RequiresConfirmation;
        }

        if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
            return RiskLevel::RequiresConfirmation;
        }

        if let DesktopAction::ClickElement { .. } = action {
            if let Some(el) = context.target_element.as_ref() {
                if Self::element_requires_confirmation(el, context.safety_privacy) {
                    return RiskLevel::RequiresConfirmation;
                }
            }
        }

        RiskLevel::Safe
    }

    /// Human-readable risk description including blocked-app or target-element context.
    pub fn describe_risk_with_context(
        action: &DesktopAction,
        context: &SafetyContext<'_>,
    ) -> String {
        if Self::is_blocked_app(context.active_process.as_deref(), context.safety_privacy)
            && !matches!(
                action,
                DesktopAction::Respond { .. }
                    | DesktopAction::ClearAnnotations
                    | DesktopAction::KeyUp { .. }
            )
        {
            let proc_name = context
                .active_process
                .as_deref()
                .unwrap_or("blocked application");
            return format!("Blocked by privacy policy for {proc_name}.");
        }

        if let Some(target) = Self::blocked_target_for_action(action, context.safety_privacy) {
            return format!("Blocked by privacy policy for \"{target}\".");
        }

        if let DesktopAction::ClickElement { element_index, .. } = action {
            if let Some(el) = context.target_element.as_ref() {
                if Self::element_requires_confirmation(el, context.safety_privacy) {
                    let label = if el.name.trim().is_empty() {
                        format!("element #{element_index}")
                    } else {
                        format!("\"{}\"", el.name.trim())
                    };
                    return format!(
                        "Clicking sensitive {} ({label}) requires confirmation.",
                        el.control_type
                    );
                }
            }
        }

        Self::describe_risk(action)
    }

    fn blocked_target_for_action<'a>(
        action: &'a DesktopAction,
        safety_privacy: &SafetyPrivacyConfig,
    ) -> Option<&'a str> {
        let target = match action {
            DesktopAction::OpenApp { name } => name.as_str(),
            DesktopAction::FocusWindow { title_or_process } => title_or_process.as_str(),
            _ => return None,
        };
        if Self::is_blocked_app(Some(target), safety_privacy)
            || target_matches_blocked_token(target, safety_privacy)
        {
            Some(target.trim())
        } else {
            None
        }
    }

    fn element_requires_confirmation(
        el: &UiElementInfo,
        safety_privacy: &SafetyPrivacyConfig,
    ) -> bool {
        let mut combined = String::new();
        combined.push_str(&el.name);
        if let Some(id) = el.automation_id.as_deref() {
            combined.push(' ');
            combined.push_str(id);
        }
        if let Some(val) = el.value_redacted.as_deref() {
            combined.push(' ');
            combined.push_str(val);
        }
        let lower = combined.to_ascii_lowercase();
        let tokens: Vec<&str> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();

        let has_token = |candidates: &[&str]| {
            candidates
                .iter()
                .any(|cand| tokens.iter().any(|t| *t == *cand))
        };

        if safety_privacy.confirm_send
            && has_token(&["send", "sending", "resend", "submit"])
        {
            return true;
        }
        if safety_privacy.confirm_delete
            && has_token(&["delete", "deleting", "remove", "erase", "trash", "discard"])
        {
            return true;
        }
        if safety_privacy.confirm_pay
            && (has_token(&["pay", "payment", "purchase", "checkout", "buy"])
                || lower.contains("submit order")
                || lower.contains("place order"))
        {
            return true;
        }
        if safety_privacy.confirm_publish
            && has_token(&["publish", "publishing", "deploy"])
        {
            return true;
        }
        false
    }

    /// Return a human-readable explanation of the action and its risk.
    pub fn describe_risk(action: &DesktopAction) -> String {
        match action {
            DesktopAction::OpenUrl { url } => {
                if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
                    format!("Opening sensitive URL \"{url}\" requires confirmation.")
                } else {
                    format!("Opening URL \"{url}\" is safe.")
                }
            }
            DesktopAction::TypeText { text } => {
                if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
                    format!(
                        "Typing potentially destructive text ({} chars) requires confirmation.",
                        text.chars().count()
                    )
                } else {
                    format!("Typing {} characters is safe.", text.chars().count())
                }
            }
            DesktopAction::Shortcut { keys } => {
                let joined = keys.join("+");
                if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
                    format!("Shortcut \"{joined}\" can disrupt the active session and requires confirmation.")
                } else {
                    format!("Shortcut \"{joined}\" is safe.")
                }
            }
            DesktopAction::PressKey { key, modifiers } => {
                let mut parts = modifiers.clone().unwrap_or_default();
                parts.push(key.clone());
                let joined = parts.join("+");
                if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
                    format!("Key press \"{joined}\" can disrupt the active session and requires confirmation.")
                } else {
                    format!("Key press \"{joined}\" is safe.")
                }
            }
            DesktopAction::KeyDown { key } => {
                if Self::evaluate(action) == RiskLevel::RequiresConfirmation {
                    format!("Holding key \"{key}\" requires confirmation.")
                } else {
                    format!("Holding key \"{key}\" is safe.")
                }
            }
            DesktopAction::KeyUp { key } => format!("Releasing key \"{key}\" is safe."),
            DesktopAction::Respond { .. } => "Responding with text is safe.".to_string(),
            DesktopAction::Move { x, y } => format!("Moving cursor to ({x}, {y}) is safe."),
            DesktopAction::Click { x, y, .. } => {
                format!("Clicking at ({x}, {y}) is safe.")
            }
            DesktopAction::ClickElement { element_index, .. } => {
                format!("Clicking UI element #{element_index} is safe.")
            }
            DesktopAction::FocusWindow { title_or_process } => {
                format!("Focusing window \"{title_or_process}\" is safe.")
            }
            DesktopAction::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => format!("Dragging from ({from_x}, {from_y}) to ({to_x}, {to_y}) is safe."),
            DesktopAction::Scroll { delta } => format!("Scrolling by {delta} is safe."),
            DesktopAction::OpenApp { name } => format!("Opening application \"{name}\" is safe."),
            DesktopAction::Wait { duration_ms } => {
                format!("Waiting for {duration_ms} ms is safe.")
            }
            DesktopAction::Annotate { kind, x, y, .. } => {
                format!("Drawing \"{kind}\" screen annotation at ({x}, {y}) is safe.")
            }
            DesktopAction::ClearAnnotations => {
                "Clearing screen annotations is safe.".to_string()
            }
        }
    }

    fn is_destructive_shortcut(keys: &[String]) -> bool {
        let norm: Vec<String> = keys.iter().map(|k| normalize_key_alias(k)).collect();

        let has = |target: &str| norm.iter().any(|k| k == target);

        // Alt+F4 closes the active window
        if has("alt") && has("f4") {
            return true;
        }
        // Ctrl+Alt+Del or Ctrl+Shift+Del
        if has("ctrl") && (has("alt") || has("shift")) && has("del") {
            return true;
        }
        // Win+L locks the workstation
        if has("win") && has("l") {
            return true;
        }
        false
    }
}

fn normalize_key_alias(key: &str) -> String {
    let lower = key.trim().to_ascii_lowercase();
    match lower.as_str() {
        "lalt" | "ralt" | "lmenu" | "rmenu" | "menu" | "alt" => "alt".to_string(),
        "lctrl" | "rctrl" | "control" | "lcontrol" | "rcontrol" | "ctrl" => "ctrl".to_string(),
        "lshift" | "rshift" | "shift" => "shift".to_string(),
        "lwin" | "rwin" | "windows" | "meta" | "super" | "win" => "win".to_string(),
        "delete" | "del" => "del".to_string(),
        _ => lower,
    }
}

fn target_matches_blocked_token(target: &str, safety_privacy: &SafetyPrivacyConfig) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();

    safety_privacy.blocked_apps.iter().any(|blocked| {
        let b_base = basename_lower(blocked.trim());
        if b_base.is_empty() {
            return false;
        }
        let b_stem = b_base.strip_suffix(".exe").unwrap_or(&b_base);
        !b_stem.is_empty() && (tokens.iter().any(|t| *t == b_stem) || lower.contains(&b_base))
    })
}

fn basename_lower(path_or_name: &str) -> String {
    path_or_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_name)
        .trim()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_urls_and_destructive_text_require_confirmation() {
        let mailto = DesktopAction::OpenUrl {
            url: "mailto:test@example.com".into(),
        };
        let checkout = DesktopAction::OpenUrl {
            url: "https://shop.example.com/checkout".into(),
        };
        let normal_url = DesktopAction::OpenUrl {
            url: "https://docs.rs".into(),
        };
        let rm_text = DesktopAction::TypeText {
            text: "rm -rf /tmp/data".into(),
        };
        let safe_text = DesktopAction::TypeText {
            text: "Hello world".into(),
        };
        let alt_f4 = DesktopAction::Shortcut {
            keys: vec!["Alt".into(), "F4".into()],
        };
        let win_l = DesktopAction::Shortcut {
            keys: vec!["Win".into(), "L".into()],
        };
        let copy = DesktopAction::Shortcut {
            keys: vec!["Ctrl".into(), "C".into()],
        };

        assert_eq!(SafetyPolicy::evaluate(&mailto), RiskLevel::RequiresConfirmation);
        assert_eq!(SafetyPolicy::evaluate(&checkout), RiskLevel::RequiresConfirmation);
        assert_eq!(SafetyPolicy::evaluate(&normal_url), RiskLevel::Safe);
        assert_eq!(SafetyPolicy::evaluate(&rm_text), RiskLevel::RequiresConfirmation);
        assert_eq!(SafetyPolicy::evaluate(&safe_text), RiskLevel::Safe);
        assert_eq!(SafetyPolicy::evaluate(&alt_f4), RiskLevel::RequiresConfirmation);
        assert_eq!(SafetyPolicy::evaluate(&win_l), RiskLevel::RequiresConfirmation);
        assert_eq!(SafetyPolicy::evaluate(&copy), RiskLevel::Safe);
        assert!(SafetyPolicy::describe_risk(&alt_f4).contains("confirmation"));
    }

    #[test]
    fn standard_actions_are_safe() {
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Respond { text: "ok".into() }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::OpenApp {
                name: "Notepad".into()
            }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Click {
                x: 10,
                y: 20,
                button: None,
                double_click: None
            }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Scroll { delta: -120 }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Move { x: 100, y: 200 }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Drag {
                from_x: 10,
                from_y: 20,
                to_x: 300,
                to_y: 400
            }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Wait { duration_ms: 500 }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Annotate {
                kind: "targetRing".into(),
                x: 50,
                y: 60,
                width: None,
                height: None,
                to_x: None,
                to_y: None,
                label: Some("Here".into()),
                color_hex: None,
            }),
            RiskLevel::Safe
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::ClearAnnotations),
            RiskLevel::Safe
        );
    }

    #[test]
    fn evaluates_press_key_and_key_down() {
        let safe_press = DesktopAction::PressKey {
            key: "enter".into(),
            modifiers: Some(vec!["ctrl".into()]),
        };
        let alt_f4_press = DesktopAction::PressKey {
            key: "f4".into(),
            modifiers: Some(vec!["alt".into()]),
        };
        let win_down = DesktopAction::KeyDown {
            key: "lwin".into(),
        };
        let shift_down = DesktopAction::KeyDown {
            key: "shift".into(),
        };
        let win_up = DesktopAction::KeyUp {
            key: "lwin".into(),
        };

        assert_eq!(SafetyPolicy::evaluate(&safe_press), RiskLevel::Safe);
        assert_eq!(
            SafetyPolicy::evaluate(&alt_f4_press),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&win_down),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(SafetyPolicy::evaluate(&shift_down), RiskLevel::Safe);
        assert_eq!(SafetyPolicy::evaluate(&win_up), RiskLevel::Safe);
    }

    #[test]
    fn evaluate_with_context_enforces_blocked_apps_and_sensitive_elements() {
        let safety_privacy = SafetyPrivacyConfig::default();

        // Blocked app (including full path + case insensitivity)
        let blocked_ctx = SafetyContext {
            active_process: Some("C:\\Program Files\\1Password\\1password.exe".into()),
            target_element: None,
            safety_privacy: &safety_privacy,
        };
        assert!(SafetyPolicy::is_blocked_app(
            blocked_ctx.active_process.as_deref(),
            &safety_privacy
        ));
        assert_eq!(
            SafetyPolicy::evaluate_with_context(
                &DesktopAction::Click {
                    x: 10,
                    y: 20,
                    button: None,
                    double_click: None,
                },
                &blocked_ctx
            ),
            RiskLevel::RequiresConfirmation
        );
        assert!(
            SafetyPolicy::describe_risk_with_context(
                &DesktopAction::TypeText { text: "abc".into() },
                &blocked_ctx
            )
            .contains("Blocked by privacy policy")
        );
        // KeyUp and Respond remain safe even on blocked apps
        assert_eq!(
            SafetyPolicy::evaluate_with_context(
                &DesktopAction::KeyUp { key: "shift".into() },
                &blocked_ctx
            ),
            RiskLevel::Safe
        );

        // Sensitive ClickElement checks
        let delete_el = UiElementInfo {
            index: 2,
            control_type: "Button".into(),
            name: "Delete Repository".into(),
            ..Default::default()
        };
        let pay_el = UiElementInfo {
            index: 3,
            control_type: "Button".into(),
            name: "Submit Order".into(),
            ..Default::default()
        };
        let display_el = UiElementInfo {
            index: 4,
            control_type: "Button".into(),
            name: "Display Settings".into(),
            ..Default::default()
        };

        let click_el = DesktopAction::ClickElement {
            element_index: 2,
            button: Some("left".into()),
            double_click: None,
        };

        let ctx_delete = SafetyContext {
            active_process: Some("chrome.exe".into()),
            target_element: Some(delete_el),
            safety_privacy: &safety_privacy,
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&click_el, &ctx_delete),
            RiskLevel::RequiresConfirmation
        );
        assert!(
            SafetyPolicy::describe_risk_with_context(&click_el, &ctx_delete)
                .contains("Delete Repository")
        );

        let ctx_pay = SafetyContext {
            active_process: Some("chrome.exe".into()),
            target_element: Some(pay_el),
            safety_privacy: &safety_privacy,
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&click_el, &ctx_pay),
            RiskLevel::RequiresConfirmation
        );

        // "Display Settings" must NOT false-positive on "pay"
        let ctx_display = SafetyContext {
            active_process: Some("chrome.exe".into()),
            target_element: Some(display_el),
            safety_privacy: &safety_privacy,
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&click_el, &ctx_display),
            RiskLevel::Safe
        );
    }

    #[test]
    fn challenger_regressions_blocked_apps_open_focus_and_modifier_aliases() {
        let safety_privacy = SafetyPrivacyConfig::default();
        let benign_ctx = SafetyContext {
            active_process: Some("explorer.exe".into()),
            target_element: None,
            safety_privacy: &safety_privacy,
        };

        let open_1p = DesktopAction::OpenApp {
            name: "1Password".into(),
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&open_1p, &benign_ctx),
            RiskLevel::RequiresConfirmation
        );
        assert!(SafetyPolicy::describe_risk_with_context(&open_1p, &benign_ctx)
            .contains("Blocked by privacy policy"));

        let focus_bw = DesktopAction::FocusWindow {
            title_or_process: "Bitwarden.exe".into(),
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&focus_bw, &benign_ctx),
            RiskLevel::RequiresConfirmation
        );
        assert!(SafetyPolicy::describe_risk_with_context(&focus_bw, &benign_ctx)
            .contains("Blocked by privacy policy"));

        let focus_bw_title = DesktopAction::FocusWindow {
            title_or_process: "Bitwarden - Vault".into(),
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&focus_bw_title, &benign_ctx),
            RiskLevel::RequiresConfirmation
        );

        let open_notepad = DesktopAction::OpenApp {
            name: "Notepad".into(),
        };
        assert_eq!(
            SafetyPolicy::evaluate_with_context(&open_notepad, &benign_ctx),
            RiskLevel::Safe
        );

        // Modifier alias normalization
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::PressKey {
                key: "f4".into(),
                modifiers: Some(vec!["lalt".into()]),
            }),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::PressKey {
                key: "f4".into(),
                modifiers: Some(vec!["rmenu".into()]),
            }),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::PressKey {
                key: "l".into(),
                modifiers: Some(vec!["lwin".into()]),
            }),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Shortcut {
                keys: vec!["lctrl".into(), "lalt".into(), "delete".into()],
            }),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::Shortcut {
                keys: vec!["rctrl".into(), "rshift".into(), "del".into()],
            }),
            RiskLevel::RequiresConfirmation
        );
        assert_eq!(
            SafetyPolicy::evaluate(&DesktopAction::KeyDown {
                key: "windows".into(),
            }),
            RiskLevel::RequiresConfirmation
        );
    }
}
