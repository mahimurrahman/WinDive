use std::ffi::c_void;

use anyhow::{bail, Result};
use windive_core::{BrowserContext, UiElementInfo};
use windows::core::{BSTR, HRESULT, VARIANT};
use windows::Win32::Foundation::{HWND, POINT, RPC_E_CHANGED_MODE, TRUE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::{VT_BOOL, VT_BSTR};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
    TreeScope_Children, TreeScope_Subtree, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId,
    UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_NamePropertyId,
    UIA_PROPERTY_ID, UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
    UIA_ValueValuePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{IsChild, IsWindow};

use crate::input::InputController;
use crate::window_ctx::WindowContext;

const MAX_LOGICAL_DEPTH: usize = 16;
const MAX_RAW_DEPTH: usize = 24;
const MAX_VISITED_NODES: usize = 2500;

#[derive(Debug, Clone, Default)]
pub struct UiTreeSnapshot {
    pub ui_tree: Option<String>,
    pub elements: Vec<UiElementInfo>,
    pub browser_context: Option<BrowserContext>,
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub struct UiAutomationReader;

impl UiAutomationReader {
    /// Reads a compact, bounded list of interactive/named UI elements from `hwnd`
    /// using batched `IUIAutomationCacheRequest` property fetching, returning lines formatted as:
    /// `- [idx] [ControlType] "Name" @(cx, cy) [wxh]`
    pub fn read_foreground_tree(hwnd: isize, max_elements: usize) -> Option<String> {
        let snap = Self::read_foreground_snapshot(hwnd, max_elements, None, None);
        snap.ui_tree
    }

    /// Reads structured `Vec<UiElementInfo>`, formatted `ui_tree` text, and `BrowserContext`
    /// from `hwnd` via batched `IUIAutomationCacheRequest`.
    pub fn read_foreground_snapshot(
        hwnd_raw: isize,
        max_elements: usize,
        process_name: Option<&str>,
        window_title: Option<&str>,
    ) -> UiTreeSnapshot {
        if hwnd_raw == 0 || max_elements == 0 {
            return UiTreeSnapshot::default();
        }

        let detected_proc = process_name
            .map(str::to_string)
            .or_else(|| WindowContext::window_process_name(hwnd_raw));
        let detected_title = window_title
            .map(str::to_string)
            .unwrap_or_else(|| WindowContext::window_title(hwnd_raw));
        let class_name = WindowContext::window_class_name(hwnd_raw);

        let mut walk_data = unsafe {
            Self::read_snapshot_inner(HWND(hwnd_raw as *mut c_void), max_elements)
        };

        if walk_data.elements.is_empty() && walk_data.doc_title.is_none() && walk_data.doc_url.is_none()
        {
            let browser_ctx = build_browser_context(
                detected_proc.as_deref(),
                class_name.as_deref(),
                &detected_title,
                &walk_data,
            );
            return UiTreeSnapshot {
                ui_tree: None,
                elements: Vec::new(),
                browser_context: browser_ctx,
            };
        }

        let lines: Vec<String> = walk_data
            .elements
            .iter()
            .map(format_element_line)
            .collect();
        let ui_tree = if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        };

        let browser_context = build_browser_context(
            detected_proc.as_deref(),
            class_name.as_deref(),
            &detected_title,
            &walk_data,
        );

        UiTreeSnapshot {
            ui_tree,
            elements: std::mem::take(&mut walk_data.elements),
            browser_context,
        }
    }

    /// Invokes a UI element using native UIA patterns (`Invoke`, `Toggle`, `SelectionItem`,
    /// `ExpandCollapse`) when left-single-clicking an interactive pattern, or falls back to
    /// `InputController::click` at `(el.cx, el.cy)`.
    pub fn click_ui_element(
        hwnd_raw: isize,
        el: &UiElementInfo,
        button: &str,
        double_click: bool,
    ) -> Result<String> {
        let norm_btn = button.trim().to_ascii_lowercase();
        let is_left_single = (norm_btn.is_empty() || norm_btn == "left") && !double_click;

        if is_left_single && !el.actions.is_empty() {
            if let Ok(detail) = unsafe { try_invoke_uia_at(hwnd_raw, el) } {
                return Ok(detail);
            }
        }

        let btn = if norm_btn.is_empty() {
            "left"
        } else {
            norm_btn.as_str()
        };
        InputController::click(el.cx, el.cy, btn, double_click)?;
        Ok(format!(
            "Clicked element [{}] ({} \"{}\") at ({}, {})",
            el.index,
            el.control_type,
            if el.is_password { "[password]" } else { el.name.as_str() },
            el.cx,
            el.cy
        ))
    }

    unsafe fn read_snapshot_inner(hwnd: HWND, max_elements: usize) -> WalkOutput {
        let mut out = WalkOutput::default();
        let Ok(_com) = ensure_com_mta() else {
            return out;
        };

        let Ok(automation): std::result::Result<IUIAutomation, _> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return out;
        };

        let Ok(cache_req) = build_cache_request(&automation) else {
            return out;
        };

        let Ok(uncached_root) = automation.ElementFromHandle(hwnd) else {
            return out;
        };

        let root_cached = retry_build_cache(&uncached_root, &cache_req);
        if let Some(root) = root_cached {
            walk_cached_subtree(&root, 0, 0, false, max_elements, &mut out);
        }

        // UWP / CoreWindow fallback when ElementFromHandle yields no elements.
        if out.elements.is_empty() && IsWindow(hwnd).as_bool() {
            if let (Ok(desktop_root), Ok(true_cond)) =
                (automation.GetRootElement(), automation.CreateTrueCondition())
            {
                if let Ok(kids) = desktop_root.FindAll(TreeScope_Children, &true_cond) {
                    let count = kids.Length().unwrap_or(0);
                    for i in 0..count {
                        let Ok(child) = kids.GetElement(i) else {
                            continue;
                        };
                        let belongs = child
                            .CurrentNativeWindowHandle()
                            .ok()
                            .is_some_and(|h| {
                                !h.0.is_null() && (h == hwnd || IsChild(hwnd, h).as_bool())
                            });
                        if !belongs {
                            continue;
                        }
                        if let Some(cached) = retry_build_cache(&child, &cache_req) {
                            walk_cached_subtree(&cached, 0, 0, false, max_elements, &mut out);
                            if !out.elements.is_empty() {
                                break;
                            }
                        }
                    }
                }
            }
        }

        out
    }
}

/// Convenience helper for invoking a [`UiElementInfo`] via UIA patterns with click fallback.
pub fn invoke_element_at(el: &UiElementInfo) -> Result<String> {
    UiAutomationReader::click_ui_element(0, el, "left", false)
}

#[derive(Default)]
struct WalkOutput {
    elements: Vec<UiElementInfo>,
    visited: usize,
    doc_title: Option<String>,
    doc_url: Option<String>,
    address_bar_url: Option<String>,
}

unsafe fn ensure_com_mta() -> Result<ComGuard, String> {
    let hr: HRESULT = CoInitializeEx(None, COINIT_MULTITHREADED);
    if hr.is_ok() {
        Ok(ComGuard(true))
    } else if hr == RPC_E_CHANGED_MODE {
        Ok(ComGuard(false))
    } else {
        Err(format!("CoInitializeEx failed: {hr:?}"))
    }
}

unsafe fn build_cache_request(automation: &IUIAutomation) -> windows::core::Result<IUIAutomationCacheRequest> {
    let cache_req = automation.CreateCacheRequest()?;
    for prop in [
        UIA_NamePropertyId,
        UIA_ControlTypePropertyId,
        UIA_AutomationIdPropertyId,
        UIA_ValueValuePropertyId,
        UIA_BoundingRectanglePropertyId,
        UIA_IsEnabledPropertyId,
        UIA_IsPasswordPropertyId,
        UIA_IsOffscreenPropertyId,
    ] {
        let _ = cache_req.AddProperty(prop);
    }
    for pat in [
        UIA_InvokePatternId,
        UIA_ValuePatternId,
        UIA_TogglePatternId,
        UIA_SelectionItemPatternId,
        UIA_ExpandCollapsePatternId,
    ] {
        let _ = cache_req.AddPattern(pat);
    }
    let _ = cache_req.SetTreeScope(TreeScope_Subtree);
    if let Ok(cond) = automation.ControlViewCondition() {
        let _ = cache_req.SetTreeFilter(&cond);
    }
    Ok(cache_req)
}

unsafe fn retry_build_cache(
    elem: &IUIAutomationElement,
    cache_req: &IUIAutomationCacheRequest,
) -> Option<IUIAutomationElement> {
    for attempt in 0..3 {
        match elem.BuildUpdatedCache(cache_req) {
            Ok(cached) => return Some(cached),
            Err(_) if attempt < 2 => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
    None
}

unsafe fn walk_cached_subtree(
    elem: &IUIAutomationElement,
    raw_depth: usize,
    logical_depth: usize,
    in_web_content: bool,
    max_elements: usize,
    out: &mut WalkOutput,
) {
    if out.elements.len() >= max_elements
        || out.visited >= MAX_VISITED_NODES
        || logical_depth > MAX_LOGICAL_DEPTH
        || raw_depth > MAX_RAW_DEPTH
    {
        return;
    }
    out.visited += 1;

    let ctrl_id = elem
        .CachedControlType()
        .unwrap_or(UIA_CONTROLTYPE_ID(0));
    let control_type = control_type_name(ctrl_id).to_string();
    let is_document = ctrl_id.0 == 50030;

    let name = elem
        .CachedName()
        .ok()
        .map(|b| clean_inline(&b.to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_default();

    let automation_id = elem
        .CachedAutomationId()
        .ok()
        .map(|b| b.to_string().trim().to_string())
        .filter(|s| !s.is_empty());

    let is_password = read_cached_is_password(elem);
    let raw_value = if is_password {
        None
    } else {
        read_cached_bstr(elem, UIA_ValueValuePropertyId)
    };

    let enabled = elem
        .CachedIsEnabled()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(true);
    let is_offscreen = elem
        .CachedIsOffscreen()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false);

    let actions = detect_cached_actions(elem, &control_type);

    // Capture browser Document title/url and address bar URL (strictly non-password).
    if is_document && !is_password {
        if out.doc_title.is_none() && !name.is_empty() {
            out.doc_title = Some(name.clone());
        }
        if out.doc_url.is_none() {
            if let Some(val) = raw_value.as_deref().filter(|v| looks_like_url(v)) {
                out.doc_url = Some(val.to_string());
            }
        }
    }
    if !is_password
        && out.address_bar_url.is_none()
        && is_address_bar_control(&control_type, &name, automation_id.as_deref())
    {
        if let Some(val) = raw_value.as_deref().filter(|v| looks_like_url(v)) {
            out.address_bar_url = Some(val.to_string());
        }
    }

    let is_anonymous_wrapper = matches!(control_type.as_str(), "Group" | "Pane" | "Custom")
        && actions.is_empty()
        && name.is_empty()
        && raw_value.is_none()
        && automation_id.is_none();

    if raw_depth > 0 && !is_offscreen {
        if let Ok(rect) = elem.CachedBoundingRectangle() {
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            let is_interactive = !actions.is_empty()
                || matches!(
                    ctrl_id.0,
                    50000 | 50002 | 50003 | 50004 | 50005 | 50007 | 50011 | 50013 | 50018 | 50019 | 50023 | 50024 | 50031
                );

            if w > 1 && h > 1 && (is_interactive || !name.is_empty() || is_password) {
                let (safe_name, value_redacted) = if is_password {
                    (
                        if name.is_empty() {
                            "[password]".to_string()
                        } else {
                            name.clone()
                        },
                        Some("[password]".to_string()),
                    )
                } else {
                    (
                        truncate_chars(&name, 80),
                        raw_value.as_deref().map(|v| truncate_chars(v, 160)),
                    )
                };

                let index = out.elements.len();
                out.elements.push(UiElementInfo {
                    index,
                    control_type: control_type.clone(),
                    name: safe_name,
                    automation_id,
                    value_redacted,
                    is_password,
                    enabled,
                    in_web_content,
                    actions: actions.clone(),
                    cx: rect.left + w / 2,
                    cy: rect.top + h / 2,
                    x: rect.left,
                    y: rect.top,
                    width: w,
                    height: h,
                });
            }
        }
    }

    if out.elements.len() >= max_elements {
        return;
    }

    let next_in_web = in_web_content || is_document;
    let next_logical_depth = if is_anonymous_wrapper {
        logical_depth
    } else {
        logical_depth + 1
    };

    let Ok(children) = elem.GetCachedChildren() else {
        return;
    };
    let count = children.Length().unwrap_or(0);
    for i in 0..count {
        if out.elements.len() >= max_elements || out.visited >= MAX_VISITED_NODES {
            break;
        }
        if let Ok(child) = children.GetElement(i) {
            walk_cached_subtree(
                &child,
                raw_depth + 1,
                next_logical_depth,
                next_in_web,
                max_elements,
                out,
            );
        }
    }
}

unsafe fn read_cached_bstr(elem: &IUIAutomationElement, prop_id: UIA_PROPERTY_ID) -> Option<String> {
    let variant: VARIANT = elem.GetCachedPropertyValue(prop_id).ok()?;
    if variant.as_raw().Anonymous.Anonymous.vt == VT_BSTR.0 {
        let bstr = BSTR::try_from(&variant).ok()?;
        let s = clean_inline(&bstr.to_string());
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    } else {
        None
    }
}

unsafe fn read_cached_is_password(elem: &IUIAutomationElement) -> bool {
    if let Ok(variant) = elem.GetCachedPropertyValueEx(UIA_IsPasswordPropertyId, TRUE.as_bool()) {
        if variant.as_raw().Anonymous.Anonymous.vt == VT_BOOL.0 {
            if let Ok(val) = bool::try_from(&variant) {
                return val;
            }
        }
    }
    elem.CachedIsPassword()
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false)
}

unsafe fn detect_cached_actions(elem: &IUIAutomationElement, control_type: &str) -> Vec<String> {
    let mut actions = Vec::new();
    if elem.GetCachedPattern(UIA_InvokePatternId).is_ok() {
        actions.push("invoke".to_string());
    }
    if elem.GetCachedPattern(UIA_TogglePatternId).is_ok() {
        actions.push("toggle".to_string());
    }
    if elem.GetCachedPattern(UIA_SelectionItemPatternId).is_ok() {
        actions.push("select".to_string());
    }
    if elem.GetCachedPattern(UIA_ExpandCollapsePatternId).is_ok() {
        actions.push("expand".to_string());
    }
    if elem.GetCachedPattern(UIA_ValuePatternId).is_ok() {
        actions.push("set_value".to_string());
    }
    if actions.is_empty() && control_type == "MenuItem" {
        actions.push("invoke".to_string());
    }
    actions
}

unsafe fn try_invoke_uia_at(hwnd_raw: isize, el: &UiElementInfo) -> Result<String> {
    let _com = ensure_com_mta().map_err(|e| anyhow::anyhow!(e))?;
    let automation: IUIAutomation =
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;

    let target = if let Ok(hit) = automation.ElementFromPoint(POINT { x: el.cx, y: el.cy }) {
        if element_matches_info(&hit, el) {
            Some(hit)
        } else {
            None
        }
    } else {
        None
    }
    .or_else(|| find_element_in_window(&automation, hwnd_raw, el));

    let elem = target.ok_or_else(|| anyhow::anyhow!("Target UIA element not found live"))?;

    if el.actions.iter().any(|a| a == "invoke") {
        if let Ok(pat) = elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        {
            pat.Invoke()?;
            return Ok(format!("Invoked [{}] \"{}\" via UIA InvokePattern", el.index, el.name));
        }
    }
    if el.actions.iter().any(|a| a == "toggle") {
        if let Ok(pat) = elem.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            pat.Toggle()?;
            return Ok(format!("Toggled [{}] \"{}\" via UIA TogglePattern", el.index, el.name));
        }
    }
    if el.actions.iter().any(|a| a == "select") {
        if let Ok(pat) =
            elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        {
            pat.Select()?;
            return Ok(format!(
                "Selected [{}] \"{}\" via UIA SelectionItemPattern",
                el.index, el.name
            ));
        }
    }
    if el.actions.iter().any(|a| a == "expand") {
        if let Ok(pat) =
            elem.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
        {
            pat.Expand()?;
            return Ok(format!(
                "Expanded [{}] \"{}\" via UIA ExpandCollapsePattern",
                el.index, el.name
            ));
        }
    }

    bail!("No live UIA action pattern available")
}

unsafe fn element_matches_info(candidate: &IUIAutomationElement, el: &UiElementInfo) -> bool {
    let ctrl_match = candidate
        .CurrentControlType()
        .ok()
        .map(|id| control_type_name(id) == el.control_type)
        .unwrap_or(false);
    if !ctrl_match {
        return false;
    }
    if !el.is_password && !el.name.is_empty() {
        let name = candidate
            .CurrentName()
            .ok()
            .map(|b| clean_inline(&b.to_string()))
            .unwrap_or_default();
        if !name.is_empty() && name != el.name && !name.starts_with(&el.name) {
            return false;
        }
    }
    true
}

unsafe fn find_element_in_window(
    automation: &IUIAutomation,
    hwnd_raw: isize,
    el: &UiElementInfo,
) -> Option<IUIAutomationElement> {
    if hwnd_raw == 0 {
        return None;
    }
    let root = automation
        .ElementFromHandle(HWND(hwnd_raw as *mut c_void))
        .ok()?;

    if let Some(auto_id) = el.automation_id.as_deref().filter(|s| !s.is_empty()) {
        let var = VARIANT::from(windows::core::BSTR::from(auto_id));
        if let Ok(cond) = automation.CreatePropertyCondition(UIA_AutomationIdPropertyId, &var) {
            if let Ok(found) = root.FindFirst(TreeScope_Subtree, &cond) {
                if element_matches_info(&found, el) {
                    return Some(found);
                }
            }
        }
    }

    if !el.is_password && !el.name.is_empty() {
        let var = VARIANT::from(windows::core::BSTR::from(el.name.as_str()));
        if let Ok(cond) = automation.CreatePropertyCondition(UIA_NamePropertyId, &var) {
            if let Ok(found) = root.FindFirst(TreeScope_Subtree, &cond) {
                if element_matches_info(&found, el) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn format_element_line(el: &UiElementInfo) -> String {
    let display_name = if el.is_password {
        "[password]".to_string()
    } else {
        truncate_chars(&el.name, 60)
    };
    let mut tags = Vec::new();
    if el.in_web_content {
        tags.push("inWeb".to_string());
    }
    if !el.enabled {
        tags.push("disabled".to_string());
    }
    if !el.actions.is_empty() {
        tags.push(format!("actions:[{}]", el.actions.join(",")));
    }
    if let Some(val) = el.value_redacted.as_deref().filter(|s| !s.is_empty()) {
        if el.is_password {
            tags.push("val=[password]".to_string());
        } else {
            tags.push(format!("val=\"{}\"", truncate_chars(val, 40)));
        }
    }
    let suffix = if tags.is_empty() {
        String::new()
    } else {
        format!(" ({})", tags.join(", "))
    };
    format!(
        "- [{}] [{}] \"{}\" @({}, {}) [{}x{}]{}",
        el.index, el.control_type, display_name, el.cx, el.cy, el.width, el.height, suffix
    )
}

fn is_address_bar_control(control_type: &str, name: &str, automation_id: Option<&str>) -> bool {
    if control_type != "Edit" && control_type != "ComboBox" {
        return false;
    }
    let id_lower = automation_id.unwrap_or("").to_ascii_lowercase();
    let name_lower = name.to_ascii_lowercase();
    id_lower.contains("addresseditbox")
        || id_lower.contains("urlbar")
        || id_lower.contains("omnibox")
        || name_lower.contains("address and search")
        || name_lower.contains("search or enter address")
        || name_lower.contains("search or enter web address")
        || name_lower == "address"
        || name_lower.contains("address bar")
}

pub(crate) fn looks_like_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(' ') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("edge://")
        || lower.starts_with("chrome://")
        || lower.starts_with("about:")
    {
        return true;
    }
    // Domain-like address bar value (e.g., "github.com/trycua/cua" or "localhost:3000")
    trimmed.contains('.') || lower.starts_with("localhost")
}

fn build_browser_context(
    process_name: Option<&str>,
    class_name: Option<&str>,
    window_title: &str,
    walk: &WalkOutput,
) -> Option<BrowserContext> {
    let browser_name = detect_browser_name(process_name, class_name)?;
    let page_title = walk
        .doc_title
        .clone()
        .or_else(|| strip_browser_suffix(window_title));
    let url = walk
        .address_bar_url
        .clone()
        .or_else(|| walk.doc_url.clone());

    let web_interactive = walk
        .elements
        .iter()
        .filter(|e| e.in_web_content && !e.actions.is_empty())
        .count();
    let interactive_count = if web_interactive > 0 {
        web_interactive
    } else {
        walk.elements
            .iter()
            .filter(|e| !e.actions.is_empty())
            .count()
    };

    Some(BrowserContext {
        is_browser: true,
        browser_name: Some(browser_name.to_string()),
        page_title,
        url,
        interactive_count,
    })
}

pub(crate) fn detect_browser_name(
    process_name: Option<&str>,
    class_name: Option<&str>,
) -> Option<&'static str> {
    let proc_lower = process_name.unwrap_or("").to_ascii_lowercase();
    match proc_lower.as_str() {
        "msedge.exe" => return Some("Microsoft Edge"),
        "chrome.exe" => return Some("Google Chrome"),
        "firefox.exe" => return Some("Mozilla Firefox"),
        "brave.exe" => return Some("Brave"),
        "opera.exe" => return Some("Opera"),
        "vivaldi.exe" => return Some("Vivaldi"),
        "arc.exe" => return Some("Arc"),
        "msedgewebview2.exe" => return Some("WebView2"),
        "iexplore.exe" => return Some("Internet Explorer"),
        _ => {}
    }

    match class_name.unwrap_or("") {
        "MozillaWindowClass" => Some("Mozilla Firefox"),
        "Chrome_WidgetWin_1" if proc_lower.is_empty() => Some("Chromium Browser"),
        _ => None,
    }
}

fn strip_browser_suffix(title: &str) -> Option<String> {
    let clean = clean_inline(title).replace('\u{200b}', "");
    let suffixes = [
        " - Google Chrome",
        " - Microsoft Edge",
        " — Mozilla Firefox",
        " - Mozilla Firefox",
        " - Brave",
        " - Vivaldi",
        " - Opera",
    ];
    let mut stripped = clean.as_str();
    for suffix in suffixes {
        if let Some(pos) = stripped.rfind(suffix) {
            stripped = &stripped[..pos];
            break;
        }
    }
    let out = stripped.trim();
    if out.is_empty() {
        None
    } else {
        Some(out.to_string())
    }
}

fn clean_inline(s: &str) -> String {
    s.replace(['\r', '\n'], " ").trim().to_string()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let prefix: String = s.chars().take(max_chars).collect();
    format!("{prefix}…")
}

fn control_type_name(id: UIA_CONTROLTYPE_ID) -> &'static str {
    match id.0 {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50016 => "Spinner",
        50017 => "StatusBar",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50022 => "ToolTip",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50027 => "Thumb",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        50034 => "Header",
        50035 => "HeaderItem",
        50036 => "Table",
        50037 => "TitleBar",
        50038 => "Separator",
        50039 => "SemanticZoom",
        50040 => "AppBar",
        _ => "Control",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_detection_and_title_stripping_work() {
        assert_eq!(
            detect_browser_name(Some("msedge.exe"), Some("Chrome_WidgetWin_1")),
            Some("Microsoft Edge")
        );
        assert_eq!(
            detect_browser_name(Some("chrome.exe"), None),
            Some("Google Chrome")
        );
        assert_eq!(
            detect_browser_name(Some("firefox.exe"), Some("MozillaWindowClass")),
            Some("Mozilla Firefox")
        );
        assert_eq!(
            detect_browser_name(Some("brave.exe"), None),
            Some("Brave")
        );
        assert_eq!(detect_browser_name(Some("notepad.exe"), None), None);

        assert_eq!(
            strip_browser_suffix("WinDive Repo - GitHub - Google Chrome"),
            Some("WinDive Repo - GitHub".to_string())
        );
        assert_eq!(
            strip_browser_suffix("Docs - Microsoft\u{200b} Edge"),
            Some("Docs".to_string())
        );
    }

    #[test]
    fn password_element_formatting_redacts_secret_values() {
        let el = UiElementInfo {
            index: 2,
            control_type: "Edit".into(),
            name: "Password".into(),
            automation_id: Some("pw".into()),
            value_redacted: Some("[password]".into()),
            is_password: true,
            enabled: true,
            in_web_content: true,
            actions: vec!["set_value".into()],
            cx: 400,
            cy: 300,
            x: 300,
            y: 280,
            width: 200,
            height: 40,
        };
        let line = format_element_line(&el);
        assert!(line.contains("[password]"));
        assert!(line.contains("inWeb"));
        assert!(!line.contains("supersecret"));
    }

    #[test]
    fn read_foreground_snapshot_does_not_panic_on_live_window() {
        let fg = WindowContext::foreground_hwnd();
        let snap = UiAutomationReader::read_foreground_snapshot(fg, 40, None, None);
        // Even if foreground is 0 in headless CI, it must not panic; if non-zero, indices are sequential.
        for (i, el) in snap.elements.iter().enumerate() {
            assert_eq!(el.index, i);
        }
    }
}
