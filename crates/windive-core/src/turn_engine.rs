use serde_json::{Map, Value};

use crate::models::{
    DesktopAction, ScreenAnnotation, StepDecision, TurnRequest, UiElementInfo,
};

/// Maps coordinates between captured screenshot image space and physical Windows display coordinates.
pub struct CoordinateMapper;

impl CoordinateMapper {
    /// Linearly map screenshot image coordinates `(ix, iy)` to physical screen coordinates,
    /// clamping to `[0..scr_w-1, 0..scr_h-1]`.
    pub fn image_to_screen(
        ix: i32,
        iy: i32,
        img_w: i32,
        img_h: i32,
        scr_w: i32,
        scr_h: i32,
    ) -> (i32, i32) {
        (
            Self::map_axis(ix, img_w, scr_w),
            Self::map_axis(iy, img_h, scr_h),
        )
    }

    /// Linearly map screenshot image coordinates `(ix, iy)` to physical virtual-screen
    /// coordinates starting at `(scr_x, scr_y)`, clamping to
    /// `[scr_x..scr_x + scr_w - 1, scr_y..scr_y + scr_h - 1]`.
    pub fn image_to_screen_with_origin(
        ix: i32,
        iy: i32,
        img_w: i32,
        img_h: i32,
        scr_x: i32,
        scr_y: i32,
        scr_w: i32,
        scr_h: i32,
    ) -> (i32, i32) {
        let sx = if scr_w <= 0 {
            scr_x
        } else {
            scr_x + Self::map_axis(ix, img_w, scr_w)
        };
        let sy = if scr_h <= 0 {
            scr_y
        } else {
            scr_y + Self::map_axis(iy, img_h, scr_h)
        };
        (sx, sy)
    }

    /// Linearly map physical virtual-screen coordinates `(sx, sy)` (origin `(scr_x, scr_y)`)
    /// back into screenshot image pixel space `[0..img_w-1, 0..img_h-1]`.
    pub fn screen_to_image_with_origin(
        sx: i32,
        sy: i32,
        scr_x: i32,
        scr_y: i32,
        scr_w: i32,
        scr_h: i32,
        img_w: i32,
        img_h: i32,
    ) -> (i32, i32) {
        (
            Self::map_to_image_axis(sx - scr_x, scr_w, img_w),
            Self::map_to_image_axis(sy - scr_y, scr_h, img_h),
        )
    }

    fn map_axis(val: i32, img_dim: i32, scr_dim: i32) -> i32 {
        if scr_dim <= 0 {
            return 0;
        }
        let max_coord = scr_dim - 1;
        let mapped = if img_dim > 0 {
            ((val as f64) * (scr_dim as f64) / (img_dim as f64)).round() as i32
        } else {
            val
        };
        mapped.clamp(0, max_coord)
    }

    fn map_to_image_axis(rel_val: i32, scr_dim: i32, img_dim: i32) -> i32 {
        if img_dim <= 0 {
            return 0;
        }
        let max_coord = img_dim - 1;
        let mapped = if scr_dim > 0 {
            ((rel_val as f64) * (img_dim as f64) / (scr_dim as f64)).round() as i32
        } else {
            rel_val
        };
        mapped.clamp(0, max_coord)
    }
}

/// Build autonomous multi-step system instructions modeled on Cloudglide's `DecisionPrompt.swift`
/// and adapted for Windows desktop control.
pub fn build_decision_prompt(req: &TurnRequest) -> String {
    let mut prompt = String::from(
        "You are WinDive, a fast autonomous Windows desktop assistant with a dedicated visual cursor.\n\
         You can move anywhere on the display, click, click indexed UI elements, double-click, right-click, drag, scroll, type text, \
         press keys/modifiers or shortcuts (`win`, `ctrl`, `alt`, `shift`, `enter`, `tab`, `esc`, etc.), focus windows, open apps/URLs, \
         wait for UI transitions, and draw screen annotations.\n\n\
         Respond ONLY with ONE valid JSON object (no markdown fences, no commentary) matching this schema:\n\
         {\"statusLabel\":\"Brief 2-4 word label\",\"message\":\"Brief reply or empty string for routine steps\",\"actions\":[...],\"annotations\":[...],\"needsVerification\":true,\"done\":false}\n\n\
         Allowed DesktopAction objects in \"actions\" (tagged by \"type\"):\n\
         - {\"type\": \"move\", \"x\": 0, \"y\": 0}\n\
         - {\"type\": \"click\", \"x\": 0, \"y\": 0, \"button\": \"left\", \"doubleClick\": false}\n\
         - {\"type\": \"clickElement\", \"elementIndex\": 0, \"button\": \"left\", \"doubleClick\": false}\n\
         - {\"type\": \"drag\", \"fromX\": 0, \"fromY\": 0, \"toX\": 100, \"toY\": 100}\n\
         - {\"type\": \"scroll\", \"delta\": -120}\n\
         - {\"type\": \"typeText\", \"text\": \"...\"}\n\
         - {\"type\": \"pressKey\", \"key\": \"enter\", \"modifiers\": [\"ctrl\"]}\n\
         - {\"type\": \"keyDown\", \"key\": \"shift\"}\n\
         - {\"type\": \"keyUp\", \"key\": \"shift\"}\n\
         - {\"type\": \"shortcut\", \"keys\": [\"ctrl\", \"c\"]}\n\
         - {\"type\": \"focusWindow\", \"titleOrProcess\": \"Google Chrome\"}\n\
         - {\"type\": \"openApp\", \"name\": \"Notepad\"}\n\
         - {\"type\": \"openUrl\", \"url\": \"https://...\"}\n\
         - {\"type\": \"wait\", \"durationMs\": 600}\n\
         - {\"type\": \"annotate\", \"kind\": \"targetRing\", \"x\": 0, \"y\": 0, \"width\": null, \"height\": null, \"toX\": null, \"toY\": null, \"label\": \"...\", \"colorHex\": \"#38bdf8\"}\n\
         - {\"type\": \"clearAnnotations\"}\n\
         - {\"type\": \"respond\", \"text\": \"...\"}\n\n\
         Allowed ScreenAnnotation objects in \"annotations\" (optional visual overlays):\n\
         - {\"kind\": \"targetRing|highlightBox|arrow|callout\", \"x\": 0, \"y\": 0, \"width\": 120, \"height\": 40, \"toX\": null, \"toY\": null, \"label\": \"...\", \"colorHex\": \"#6366f1\"}\n\n\
         Autonomous Observe-Act-Verify & Grounded Q&A Rules:\n\
         1. Coordinates & Elements: Prefer {\"type\": \"clickElement\", \"elementIndex\": N} when a target control is listed in UI Automation elements. Otherwise express all (x, y), (fromX, fromY), and (toX, toY) coordinates in the attached screenshot's image pixel space, aiming at the visual center of the target control.\n\
         2. Multi-step loop: Execute 1 reversible step at a time (or a click + typeText sequence on a newly focused input field), then let WinDive capture a fresh verification screenshot.\n\
         3. Grounded Screen & Browser Q&A: When the user asks what is on the screen, what happened, or asks to read/explain visible content (including browser pages, dialogs, errors, or prior actions), inspect the attached screenshot, UI Automation elements, browser context, and previous outcomes. Answer accurately and directly in \"message\" with \"actions\": [], \"needsVerification\": false, and \"done\": true. Never invent unseen UI content or claim an action succeeded unless verified.\n\
         4. Verification flags: Set \"needsVerification\": true and \"done\": false when another step or visual check is needed. Set \"needsVerification\": false and \"done\": true once finished (or when replying directly with \"actions\": []).\n\
         5. Quiet routine steps: Never narrate routine clicks or intermediate actions in \"message\" when \"statusLabel\" suffices — set \"message\": \"\" for routine steps and only populate \"message\" for final answers, completions, or questions.",
    );

    let mut context_lines = Vec::new();
    let total_steps = req.max_steps.max(req.step_index + 1);
    context_lines.push(format!("Step progress: {} of {}", req.step_index + 1, total_steps));

    if let (Some(iw), Some(ih)) = (req.image_width, req.image_height) {
        context_lines.push(format!("Screenshot dimensions: {iw}x{ih}"));
    } else if req.share_screen {
        context_lines.push("Screen screenshot is attached.".to_string());
    }
    if let (Some(sw), Some(sh)) = (req.screen_width, req.screen_height) {
        let sx = req.screen_x.unwrap_or(0);
        let sy = req.screen_y.unwrap_or(0);
        if sx != 0 || sy != 0 {
            context_lines.push(format!(
                "Physical virtual screen: origin ({sx}, {sy}), dimensions {sw}x{sh}"
            ));
        } else {
            context_lines.push(format!("Physical screen dimensions: {sw}x{sh}"));
        }
    }
    if let Some(title) = req.active_window_title.as_deref().filter(|s| !s.is_empty()) {
        context_lines.push(format!("Active window: {title}"));
    }
    if let Some(proc_name) = req.active_process.as_deref().filter(|s| !s.is_empty()) {
        context_lines.push(format!("Active process: {proc_name}"));
    }
    if let Some(browser) = req.browser_context.as_ref().filter(|b| b.is_browser) {
        let mut parts = Vec::new();
        if let Some(name) = browser.browser_name.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("browser={name}"));
        }
        if let Some(page_title) = browser.page_title.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("title=\"{page_title}\""));
        }
        if let Some(url) = browser.url.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("url={url}"));
        }
        parts.push(format!("interactiveElements={}", browser.interactive_count));
        context_lines.push(format!("Browser context: {}", parts.join(" | ")));
    }
    if !req.open_windows.is_empty() {
        context_lines.push(format!("Open windows: {}", req.open_windows.join(" | ")));
    }
    if !req.conversation_history.is_empty() {
        context_lines.push("Recent conversation history:".to_string());
        let start = req.conversation_history.len().saturating_sub(6);
        for entry in &req.conversation_history[start..] {
            let p = truncate_inline(&entry.prompt, 140);
            let r = truncate_inline(&entry.response, 220);
            context_lines.push(format!("- User: {p} -> Assistant: {r}"));
        }
    }
    if let Some(ui_ctx) = format_ui_tree_for_prompt(req) {
        context_lines.push("UI Automation elements (coordinates in screenshot image space):".to_string());
        context_lines.push(ui_ctx);
    }
    if !req.previous_outcomes.is_empty() {
        context_lines.push("Previous outcomes:".to_string());
        for outcome in &req.previous_outcomes {
            let status = if outcome.succeeded { "OK" } else { "FAILED" };
            if outcome.detail.trim().is_empty() {
                context_lines.push(format!("- [{status}] {}", outcome.action_label));
            } else {
                context_lines.push(format!(
                    "- [{status}] {}: {}",
                    outcome.action_label, outcome.detail
                ));
            }
        }
    }

    if !context_lines.is_empty() {
        prompt.push_str("\n\nContext:\n");
        prompt.push_str(&context_lines.join("\n"));
    }

    prompt
}

/// Format UI elements or raw UI tree text into screenshot image-space coordinates for LLM prompts.
pub fn format_ui_tree_for_prompt(req: &TurnRequest) -> Option<String> {
    if !req.ui_elements.is_empty() {
        let lines: Vec<String> = req
            .ui_elements
            .iter()
            .map(|el| format_ui_element_for_prompt(el, req))
            .collect();
        return Some(lines.join("\n"));
    }

    let raw = req.ui_tree.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    Some(remap_ui_tree_text_to_image_space(raw, req))
}

fn format_ui_element_for_prompt(el: &UiElementInfo, req: &TurnRequest) -> String {
    let (ix, iy) = map_screen_point_for_prompt(el.cx, el.cy, req);
    let label = if el.is_password {
        "[password]".to_string()
    } else {
        truncate_inline(&el.name, 60)
    };
    let mut extras = Vec::new();
    if el.in_web_content {
        extras.push("inWeb".to_string());
    }
    if !el.enabled {
        extras.push("disabled".to_string());
    }
    if !el.actions.is_empty() {
        extras.push(format!("actions:[{}]", el.actions.join(",")));
    }
    if let Some(val) = el.value_redacted.as_deref().filter(|s| !s.is_empty()) {
        if el.is_password {
            extras.push("val=[REDACTED]".to_string());
        } else {
            extras.push(format!("val=\"{}\"", truncate_inline(val, 40)));
        }
    }
    let suffix = if extras.is_empty() {
        String::new()
    } else {
        format!(" ({})", extras.join(", "))
    };
    format!(
        "- [{}] [{}] \"{}\" @({}, {}) [{}x{}]{}",
        el.index, el.control_type, label, ix, iy, el.width, el.height, suffix
    )
}

fn map_screen_point_for_prompt(sx: i32, sy: i32, req: &TurnRequest) -> (i32, i32) {
    match (
        req.screen_width,
        req.screen_height,
        req.image_width,
        req.image_height,
    ) {
        (Some(sw), Some(sh), Some(iw), Some(ih)) if sw > 0 && sh > 0 && iw > 0 && ih > 0 => {
            CoordinateMapper::screen_to_image_with_origin(
                sx,
                sy,
                req.screen_x.unwrap_or(0),
                req.screen_y.unwrap_or(0),
                sw,
                sh,
                iw,
                ih,
            )
        }
        _ => (sx, sy),
    }
}

fn remap_ui_tree_text_to_image_space(tree: &str, req: &TurnRequest) -> String {
    let needs_remap = match (
        req.screen_width,
        req.screen_height,
        req.image_width,
        req.image_height,
    ) {
        (Some(sw), Some(sh), Some(iw), Some(ih)) if sw > 0 && sh > 0 && iw > 0 && ih > 0 => {
            sw != iw || sh != ih || req.screen_x.unwrap_or(0) != 0 || req.screen_y.unwrap_or(0) != 0
        }
        _ => false,
    };

    if !needs_remap {
        return tree.to_string();
    }

    tree.lines()
        .map(|line| remap_line_coords(line, req))
        .collect::<Vec<_>>()
        .join("\n")
}

fn remap_line_coords(line: &str, req: &TurnRequest) -> String {
    let Some(at_pos) = line.rfind("@(") else {
        return line.to_string();
    };
    let after_at = &line[at_pos + 2..];
    let Some(close_rel) = after_at.find(')') else {
        return line.to_string();
    };
    let coords_str = &after_at[..close_rel];
    let mut parts = coords_str.split(',');
    let (Some(xs), Some(ys), None) = (parts.next(), parts.next(), parts.next()) else {
        return line.to_string();
    };
    let (Ok(sx), Ok(sy)) = (xs.trim().parse::<i32>(), ys.trim().parse::<i32>()) else {
        return line.to_string();
    };
    let (ix, iy) = map_screen_point_for_prompt(sx, sy, req);
    format!(
        "{}@({ix}, {iy}){}",
        &line[..at_pos],
        &after_at[close_rel + 1..]
    )
}

fn truncate_inline(input: &str, max_chars: usize) -> String {
    let cleaned = input.replace(['\r', '\n'], " ");
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let s: String = trimmed.chars().take(max_chars).collect();
        format!("{s}…")
    }
}

/// Parse an LLM decision payload cleanly, supporting fenced JSON, `"type"` and `"kind"` action
/// tags, Cloudglide field aliases (`"deltaY"`, `"modifiers"` + `"key"`, `"appName"`), and plain-text fallback.
pub fn parse_step_decision(raw: &str) -> StepDecision {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return StepDecision {
            done: true,
            needs_verification: false,
            ..Default::default()
        };
    }

    if let Some(Value::Object(obj)) = extract_json_object(trimmed) {
        return decision_from_object(&obj);
    }

    StepDecision {
        status_label: String::new(),
        message: trimmed.to_string(),
        actions: Vec::new(),
        annotations: Vec::new(),
        needs_verification: false,
        done: true,
    }
}

/// Parse an LLM response into `(message, actions)`, falling back to plain text
/// if the model did not emit valid JSON.
pub fn parse_model_json(raw: &str) -> (String, Vec<DesktopAction>) {
    let decision = parse_step_decision(raw);
    (decision.message, decision.actions)
}

fn decision_from_object(obj: &Map<String, Value>) -> StepDecision {
    let status_label = get_str(obj, &["statusLabel", "status_label", "status"])
        .unwrap_or_default();
    let message = get_str(obj, &["message", "reply", "text"]).unwrap_or_default();

    let actions = obj
        .get("actions")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_action_value).collect::<Vec<_>>())
        .unwrap_or_default();

    let annotations = obj
        .get("annotations")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_annotation_value).collect::<Vec<_>>())
        .unwrap_or_default();

    let needs_verification =
        get_bool(obj, &["needsVerification", "needs_verification"]).unwrap_or(false);
    let done = get_bool(obj, &["done"])
        .unwrap_or_else(|| actions.is_empty() && !needs_verification);

    StepDecision {
        status_label,
        message,
        actions,
        annotations,
        needs_verification,
        done,
    }
}

fn parse_action_value(val: &Value) -> Option<DesktopAction> {
    let obj = val.as_object()?;
    let raw_tag = get_str(obj, &["type", "kind"])?;
    let normalized_tag: String = raw_tag
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .map(|c| c.to_ascii_lowercase())
        .collect();

    match normalized_tag.as_str() {
        "respond" | "reply" | "message" => {
            let text = get_str(obj, &["text", "message"]).unwrap_or_default();
            Some(DesktopAction::Respond { text })
        }
        "move" | "movecursor" | "hover" => {
            let x = get_i32(obj, &["x"])?;
            let y = get_i32(obj, &["y"])?;
            Some(DesktopAction::Move { x, y })
        }
        "click" | "doubleclick" | "rightclick" => {
            let x = get_i32(obj, &["x"])?;
            let y = get_i32(obj, &["y"])?;
            let mut button = get_str(obj, &["button"]);
            if button.is_none() && normalized_tag == "rightclick" {
                button = Some("right".to_string());
            }
            let mut double_click = get_bool(obj, &["doubleClick", "double_click"]);
            if double_click.is_none() && normalized_tag == "doubleclick" {
                double_click = Some(true);
            }
            Some(DesktopAction::Click {
                x,
                y,
                button,
                double_click,
            })
        }
        "drag" => {
            let from_x = get_i32(obj, &["fromX", "from_x", "startX", "x"])?;
            let from_y = get_i32(obj, &["fromY", "from_y", "startY", "y"])?;
            let to_x = get_i32(obj, &["toX", "to_x", "endX"])?;
            let to_y = get_i32(obj, &["toY", "to_y", "endY"])?;
            Some(DesktopAction::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            })
        }
        "typetext" | "type" | "write" => {
            let text = get_str(obj, &["text", "value"])?;
            Some(DesktopAction::TypeText { text })
        }
        "clickelement" | "clickui" | "elementclick" => {
            let element_index = get_u64(
                obj,
                &["elementIndex", "element_index", "index", "elementId", "id"],
            )? as usize;
            let button = get_str(obj, &["button"]);
            let double_click = get_bool(obj, &["doubleClick", "double_click"]);
            Some(DesktopAction::ClickElement {
                element_index,
                button,
                double_click,
            })
        }
        "focuswindow" | "activatewindow" | "switchwindow" => {
            let title_or_process = get_str(
                obj,
                &["titleOrProcess", "title_or_process", "title", "process", "target"],
            )?;
            Some(DesktopAction::FocusWindow { title_or_process })
        }
        "keydown" => {
            let key = get_str(obj, &["key"])?;
            Some(DesktopAction::KeyDown { key })
        }
        "keyup" => {
            let key = get_str(obj, &["key"])?;
            Some(DesktopAction::KeyUp { key })
        }
        "presskey" | "keypress" => {
            if let Some(key) = get_str(obj, &["key"]).filter(|k| !k.trim().is_empty()) {
                let mods = extract_modifiers(obj);
                Some(DesktopAction::PressKey {
                    key: key.trim().to_string(),
                    modifiers: if mods.is_empty() { None } else { Some(mods) },
                })
            } else {
                let keys = extract_shortcut_keys(obj)?;
                Some(DesktopAction::Shortcut { keys })
            }
        }
        "shortcut" | "hotkey" | "keycombo" => {
            let keys = extract_shortcut_keys(obj)?;
            Some(DesktopAction::Shortcut { keys })
        }
        "scroll" => {
            let delta = get_i32(obj, &["delta", "deltaY", "delta_y", "amount"])?;
            Some(DesktopAction::Scroll { delta })
        }
        "openapp" | "launchapp" => {
            let name = get_str(obj, &["name", "appName", "app_name", "app"])?;
            Some(DesktopAction::OpenApp { name })
        }
        "openurl" => {
            let url = get_str(obj, &["url", "href"])?;
            Some(DesktopAction::OpenUrl { url })
        }
        "wait" | "sleep" | "pause" => {
            let duration_ms = if let Some(ms) = get_u64(obj, &["durationMs", "duration_ms", "ms"]) {
                ms
            } else if let Some(secs) = get_f64(obj, &["seconds", "durationSeconds"]) {
                (secs.max(0.0) * 1000.0).round() as u64
            } else {
                get_u64(obj, &["duration"]).unwrap_or(500)
            };
            Some(DesktopAction::Wait { duration_ms })
        }
        "annotate" | "annotation" => {
            let x = get_i32(obj, &["x"])?;
            let y = get_i32(obj, &["y"])?;
            let width = get_i32(obj, &["width", "w"]);
            let height = get_i32(obj, &["height", "h"]);
            let to_x = get_i32(obj, &["toX", "to_x"]);
            let to_y = get_i32(obj, &["toY", "to_y"]);
            let label = get_str(obj, &["label"]);
            let color_hex = get_str(obj, &["colorHex", "color_hex", "color"]);
            let kind = resolve_annotation_kind(obj, width, &label);
            Some(DesktopAction::Annotate {
                kind,
                x,
                y,
                width,
                height,
                to_x,
                to_y,
                label,
                color_hex,
            })
        }
        "clearannotations" => Some(DesktopAction::ClearAnnotations),
        _ => None,
    }
}

fn resolve_annotation_kind(
    obj: &Map<String, Value>,
    width: Option<i32>,
    label: &Option<String>,
) -> String {
    if let Some(k) = get_str(obj, &["annotationKind", "annotation_kind", "shape", "style"]) {
        if !k.trim().is_empty() {
            return k;
        }
    }
    if obj.contains_key("type") {
        if let Some(k) = get_str(obj, &["kind"]) {
            if !k.trim().is_empty() {
                return k;
            }
        }
    }
    if width.is_some() {
        "highlightBox".to_string()
    } else if label.is_some() {
        "callout".to_string()
    } else {
        "targetRing".to_string()
    }
}

fn parse_annotation_value(val: &Value) -> Option<ScreenAnnotation> {
    let obj = val.as_object()?;
    let x = get_i32(obj, &["x"])?;
    let y = get_i32(obj, &["y"])?;
    let width = get_i32(obj, &["width", "w"]);
    let height = get_i32(obj, &["height", "h"]);
    let to_x = get_i32(obj, &["toX", "to_x"]);
    let to_y = get_i32(obj, &["toY", "to_y"]);
    let label = get_str(obj, &["label"]);
    let color_hex = get_str(obj, &["colorHex", "color_hex", "color"]);
    let kind = get_str(obj, &["kind", "type", "shape"])
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if width.is_some() {
                "highlightBox".to_string()
            } else {
                "targetRing".to_string()
            }
        });

    Some(ScreenAnnotation {
        kind,
        x,
        y,
        width,
        height,
        to_x,
        to_y,
        label,
        color_hex,
    })
}

fn extract_modifiers(obj: &Map<String, Value>) -> Vec<String> {
    let mut mods = Vec::new();
    if let Some(val) = obj.get("modifiers") {
        match val {
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        mods.push(s.to_string());
                    }
                }
            }
            Value::String(s) => {
                for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
                    mods.push(part.to_string());
                }
            }
            _ => {}
        }
    }
    mods
}

fn extract_shortcut_keys(obj: &Map<String, Value>) -> Option<Vec<String>> {
    let mut keys = Vec::new();
    if let Some(val) = obj.get("keys") {
        match val {
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        keys.push(s.to_string());
                    }
                }
            }
            Value::String(s) => {
                for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
                    keys.push(part.to_string());
                }
            }
            _ => {}
        }
    }

    if keys.is_empty() {
        if let Some(mods) = obj.get("modifiers").and_then(Value::as_array) {
            for m in mods {
                if let Some(s) = m.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    keys.push(s.to_string());
                }
            }
        }
        if let Some(key) = get_str(obj, &["key"]) {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                keys.push(trimmed.to_string());
            }
        }
    }

    if keys.is_empty() {
        None
    } else {
        Some(keys)
    }
}

fn get_str(obj: &Map<String, Value>, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(s) = obj.get(*name).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

fn get_bool(obj: &Map<String, Value>, names: &[&str]) -> Option<bool> {
    for name in names {
        if let Some(b) = obj.get(*name).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

fn get_i32(obj: &Map<String, Value>, names: &[&str]) -> Option<i32> {
    for name in names {
        if let Some(v) = obj.get(*name) {
            if let Some(n) = v.as_i64() {
                if let Ok(c) = i32::try_from(n) {
                    return Some(c);
                }
            } else if let Some(n) = v.as_u64() {
                if let Ok(c) = i32::try_from(n) {
                    return Some(c);
                }
            } else if let Some(n) = v.as_f64() {
                if n.is_finite() {
                    return Some(n.round() as i32);
                }
            }
        }
    }
    None
}

fn get_u64(obj: &Map<String, Value>, names: &[&str]) -> Option<u64> {
    for name in names {
        if let Some(v) = obj.get(*name) {
            if let Some(n) = v.as_u64() {
                return Some(n);
            } else if let Some(n) = v.as_i64() {
                if n >= 0 {
                    return Some(n as u64);
                }
            } else if let Some(n) = v.as_f64() {
                if n.is_finite() && n >= 0.0 {
                    return Some(n.round() as u64);
                }
            }
        }
    }
    None
}

fn get_f64(obj: &Map<String, Value>, names: &[&str]) -> Option<f64> {
    for name in names {
        if let Some(v) = obj.get(*name) {
            if let Some(n) = v.as_f64() {
                if n.is_finite() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn extract_json_object(trimmed: &str) -> Option<Value> {
    if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed) {
        return Some(val);
    }

    if let Some(fenced) = extract_fenced_json(trimmed) {
        if let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(fenced) {
            return Some(val);
        }
        if let Some(val) = extract_balanced_json_object(fenced) {
            return Some(val);
        }
    }

    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            if let Ok(val @ Value::Object(_)) =
                serde_json::from_str::<Value>(&trimmed[start..=end])
            {
                return Some(val);
            }
        }
    }

    extract_balanced_json_object(trimmed)
}

fn extract_fenced_json(text: &str) -> Option<&str> {
    let start_fence = text.find("```")?;
    let after_fence = &text[start_fence + 3..];
    let end_fence = after_fence.find("```")?;
    let raw_body = &after_fence[..end_fence];
    let trimmed = raw_body.trim();
    if trimmed.starts_with('{') {
        return Some(trimmed);
    }
    if let Some(newline_idx) = raw_body.find('\n') {
        return Some(raw_body[newline_idx + 1..].trim());
    }
    if let Some(brace_idx) = raw_body.find('{') {
        return Some(raw_body[brace_idx..].trim());
    }
    Some(trimmed)
}

fn extract_balanced_json_object(text: &str) -> Option<Value> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i;
            let mut depth = 0usize;
            let mut in_string = false;
            let mut escape = false;
            let mut j = i;
            while j < bytes.len() {
                let ch = bytes[j];
                if in_string {
                    if escape {
                        escape = false;
                    } else if ch == b'\\' {
                        escape = true;
                    } else if ch == b'"' {
                        in_string = false;
                    }
                } else {
                    match ch {
                        b'"' => in_string = true,
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                if let Ok(val @ Value::Object(_)) =
                                    serde_json::from_str::<Value>(&text[start..=j])
                                {
                                    return Some(val);
                                }
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ActionOutcome, BrowserContext, MemoryEntry, ProviderKind};

    #[test]
    fn coordinate_mapper_scales_and_clamps_to_physical_screen() {
        // Exact 1.5x scaling from 1280x720 screenshot to 1920x1080 screen
        assert_eq!(
            CoordinateMapper::image_to_screen(640, 360, 1280, 720, 1920, 1080),
            (960, 540)
        );
        // Edge coordinates clamp cleanly to [0..scr_w-1, 0..scr_h-1]
        assert_eq!(
            CoordinateMapper::image_to_screen(-25, 1000, 1280, 720, 1920, 1080),
            (0, 1079)
        );
        assert_eq!(
            CoordinateMapper::image_to_screen(1280, 720, 1280, 720, 1920, 1080),
            (1919, 1079)
        );
        // Zero/invalid dimensions do not panic or divide by zero
        assert_eq!(
            CoordinateMapper::image_to_screen(150, 250, 0, 0, 1920, 1080),
            (150, 250)
        );
        assert_eq!(
            CoordinateMapper::image_to_screen(150, 250, 1280, 720, 0, 0),
            (0, 0)
        );
    }

    #[test]
    fn coordinate_mapper_handles_negative_multi_monitor_origins() {
        // Virtual desktop spanning [-1920..1919, -200..1079] => 3840x1280
        // Downscaled screenshot 1920x640 (exact 2x scale)
        assert_eq!(
            CoordinateMapper::image_to_screen_with_origin(0, 0, 1920, 640, -1920, -200, 3840, 1280),
            (-1920, -200)
        );
        assert_eq!(
            CoordinateMapper::image_to_screen_with_origin(
                960, 320, 1920, 640, -1920, -200, 3840, 1280
            ),
            (0, 440)
        );
        assert_eq!(
            CoordinateMapper::image_to_screen_with_origin(
                1920, 640, 1920, 640, -1920, -200, 3840, 1280
            ),
            (1919, 1079)
        );

        // Inverse mapping back to image space
        assert_eq!(
            CoordinateMapper::screen_to_image_with_origin(
                -1920, -200, -1920, -200, 3840, 1280, 1920, 640
            ),
            (0, 0)
        );
        assert_eq!(
            CoordinateMapper::screen_to_image_with_origin(
                0, 440, -1920, -200, 3840, 1280, 1920, 640
            ),
            (960, 320)
        );
    }

    #[test]
    fn decision_prompt_includes_context_and_schema() {
        let req = TurnRequest {
            prompt: "What is on my screen?".into(),
            provider: ProviderKind::Groq,
            model: None,
            share_screen: true,
            screenshot_base64: None,
            active_window_title: Some("Visual Studio Code".into()),
            active_process: Some("Code.exe".into()),
            screen_x: Some(-1920),
            screen_y: Some(0),
            screen_width: Some(3840),
            screen_height: Some(1080),
            image_width: Some(1920),
            image_height: Some(540),
            open_windows: vec!["Visual Studio Code".into(), "Google Chrome".into()],
            ui_tree: None,
            browser_context: Some(BrowserContext {
                is_browser: true,
                browser_name: Some("Google Chrome".into()),
                page_title: Some("WinDive Docs".into()),
                url: Some("https://example.com/docs".into()),
                interactive_count: 14,
            }),
            ui_elements: vec![UiElementInfo {
                index: 2,
                control_type: "Button".into(),
                name: "Submit".into(),
                automation_id: Some("submit-btn".into()),
                value_redacted: None,
                is_password: false,
                enabled: true,
                in_web_content: true,
                actions: vec!["invoke".into()],
                cx: 0,
                cy: 540,
                x: -40,
                y: 520,
                width: 80,
                height: 40,
            }],
            conversation_history: vec![MemoryEntry {
                id: "1".into(),
                timestamp: "2026-12-16T00:00:00Z".into(),
                prompt: "Open Chrome".into(),
                response: "Opened Chrome.".into(),
                provider: "Groq".into(),
            }],
            step_index: 1,
            max_steps: 10,
            previous_outcomes: vec![ActionOutcome {
                action_label: "Click (320, 180)".into(),
                succeeded: true,
                detail: "Clicked search input".into(),
            }],
        };
        let prompt = build_decision_prompt(&req);
        assert!(prompt.contains("DesktopAction"));
        assert!(prompt.contains("clickElement"));
        assert!(prompt.contains("pressKey"));
        assert!(prompt.contains("keyDown"));
        assert!(prompt.contains("keyUp"));
        assert!(prompt.contains("focusWindow"));
        assert!(prompt.contains("Grounded Screen & Browser Q&A"));
        assert!(!prompt.contains("mailSearch"));
        assert!(!prompt.contains("mailSend"));
        assert!(prompt.contains("Visual Studio Code"));
        assert!(prompt.contains("Google Chrome"));
        assert!(prompt.contains("Code.exe"));
        assert!(prompt.contains("origin (-1920, 0)"));
        assert!(prompt.contains("3840x1080"));
        assert!(prompt.contains("1920x540"));
        assert!(prompt.contains("WinDive Docs"));
        assert!(prompt.contains("https://example.com/docs"));
        // Physical (0, 540) on [-1920..1919, 0..1079] maps to image-space (960, 270)
        assert!(prompt.contains("[2] [Button] \"Submit\" @(960, 270)"));
        assert!(prompt.contains("Open Chrome -> Assistant: Opened Chrome."));
        assert!(prompt.contains("2 of 10"));
        assert!(prompt.contains("Click (320, 180)"));
        assert!(prompt.contains("needsVerification"));
    }

    #[test]
    fn remaps_legacy_ui_tree_text_coords_to_image_space() {
        let req = TurnRequest {
            screen_x: Some(0),
            screen_y: Some(0),
            screen_width: Some(1920),
            screen_height: Some(1080),
            image_width: Some(1280),
            image_height: Some(720),
            ui_tree: Some("- [Button] \"Save\" @(960, 540) [80x32]".into()),
            ..Default::default()
        };
        let formatted = format_ui_tree_for_prompt(&req).unwrap();
        assert_eq!(formatted, "- [Button] \"Save\" @(640, 360) [80x32]");
    }

    #[test]
    fn parses_new_computer_use_actions() {
        let raw = r#"{
          "statusLabel": "Using keyboard & UIA",
          "message": "",
          "actions": [
            {"type": "clickElement", "elementIndex": 4, "button": "left", "doubleClick": true},
            {"type": "pressKey", "key": "enter", "modifiers": ["ctrl"]},
            {"type": "keyDown", "key": "shift"},
            {"type": "keyUp", "key": "shift"},
            {"type": "focusWindow", "titleOrProcess": "msedge.exe"}
          ],
          "needsVerification": true,
          "done": false
        }"#;
        let decision = parse_step_decision(raw);
        assert_eq!(
            decision.actions,
            vec![
                DesktopAction::ClickElement {
                    element_index: 4,
                    button: Some("left".into()),
                    double_click: Some(true),
                },
                DesktopAction::PressKey {
                    key: "enter".into(),
                    modifiers: Some(vec!["ctrl".into()]),
                },
                DesktopAction::KeyDown {
                    key: "shift".into()
                },
                DesktopAction::KeyUp {
                    key: "shift".into()
                },
                DesktopAction::FocusWindow {
                    title_or_process: "msedge.exe".into()
                },
            ]
        );
    }

    #[test]
    fn parses_clean_and_fenced_json() {
        let raw = r#"```json
        {
          "message": "Opening Notepad for you.",
          "actions": [
            {"type": "openApp", "name": "Notepad"}
          ]
        }
        ```"#;
        let (msg, actions) = parse_model_json(raw);
        assert_eq!(msg, "Opening Notepad for you.");
        assert_eq!(
            actions,
            vec![DesktopAction::OpenApp {
                name: "Notepad".into()
            }]
        );
    }

    #[test]
    fn parses_cloudglide_style_step_decision_with_kind_and_annotations() {
        let raw = r##"Sure, executing step:
```json
{
  "statusLabel": "Scrolling & launching",
  "message": "",
  "actions": [
    {"kind": "move", "x": 400.2, "y": 250.8},
    {"kind": "scroll", "deltaY": -240},
    {"kind": "shortcut", "modifiers": ["ctrl", "shift"], "key": "p"},
    {"kind": "openApp", "appName": "Calculator"},
    {"kind": "drag", "fromX": 10, "fromY": 20, "toX": 300, "toY": 400},
    {"kind": "wait", "durationMs": 750},
    {"type": "annotate", "kind": "highlightBox", "x": 100, "y": 120, "width": 200, "height": 40, "label": "Input", "colorHex": "#6366f1"},
    {"kind": "clearAnnotations"}
  ],
  "annotations": [
    {
      "kind": "targetRing",
      "x": 400,
      "y": 251,
      "label": "Target button",
      "colorHex": "#38bdf8"
    }
  ],
  "needsVerification": true,
  "done": false
}
```"##;

        let decision = parse_step_decision(raw);
        assert_eq!(decision.status_label, "Scrolling & launching");
        assert_eq!(decision.message, "");
        assert!(decision.needs_verification);
        assert!(!decision.done);
        assert_eq!(decision.annotations.len(), 1);
        assert_eq!(decision.annotations[0].kind, "targetRing");
        assert_eq!(decision.annotations[0].label.as_deref(), Some("Target button"));
        assert_eq!(decision.annotations[0].color_hex.as_deref(), Some("#38bdf8"));
        assert_eq!(
            decision.actions,
            vec![
                DesktopAction::Move { x: 400, y: 251 },
                DesktopAction::Scroll { delta: -240 },
                DesktopAction::Shortcut {
                    keys: vec!["ctrl".into(), "shift".into(), "p".into()]
                },
                DesktopAction::OpenApp {
                    name: "Calculator".into()
                },
                DesktopAction::Drag {
                    from_x: 10,
                    from_y: 20,
                    to_x: 300,
                    to_y: 400
                },
                DesktopAction::Wait { duration_ms: 750 },
                DesktopAction::Annotate {
                    kind: "highlightBox".into(),
                    x: 100,
                    y: 120,
                    width: Some(200),
                    height: Some(40),
                    to_x: None,
                    to_y: None,
                    label: Some("Input".into()),
                    color_hex: Some("#6366f1".into()),
                },
                DesktopAction::ClearAnnotations,
            ]
        );
    }

    #[test]
    fn falls_back_to_plain_text_when_not_json() {
        let raw = "Sure, I can help with that right away.";
        let decision = parse_step_decision(raw);
        assert_eq!(decision.message, raw);
        assert!(decision.actions.is_empty());
        assert!(decision.done);
        assert!(!decision.needs_verification);

        let (msg, actions) = parse_model_json(raw);
        assert_eq!(msg, raw);
        assert!(actions.is_empty());
    }

    #[test]
    fn challenger_regressions_remap_ui_tree_preserves_at_paren_in_element_name() {
        let req = TurnRequest {
            screen_x: Some(0),
            screen_y: Some(0),
            screen_width: Some(1920),
            screen_height: Some(1080),
            image_width: Some(960),
            image_height: Some(540),
            ui_tree: Some(
                "- [Button] \"Send @(work)\" @(960, 540) [80x32] (actions:[invoke])\n\
                 - [Edit] \"Email @(1, 2) field\" @(1920, 1080) [200x28]"
                    .into(),
            ),
            ..Default::default()
        };
        let formatted = format_ui_tree_for_prompt(&req).unwrap();
        assert_eq!(
            formatted,
            "- [Button] \"Send @(work)\" @(480, 270) [80x32] (actions:[invoke])\n\
             - [Edit] \"Email @(1, 2) field\" @(959, 539) [200x28]"
        );
    }
}
