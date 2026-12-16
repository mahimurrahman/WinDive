use std::ffi::c_void;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, POINT};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ASFW_ANY, GWL_EXSTYLE,
    HWND_TOPMOST, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE,
    WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};

const MAX_VISIBLE_WINDOWS: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForegroundWindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub process_name: String,
}

#[derive(Debug, Clone)]
pub struct WindowCandidate {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub process_name: String,
    pub minimized: bool,
}

pub struct WindowContext;

impl WindowContext {
    /// Returns information about the current foreground window, if any.
    pub fn get_foreground_window() -> Option<ForegroundWindowInfo> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() || hwnd.0.is_null() {
                return None;
            }

            let title = read_window_title(hwnd);
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let process_name = if pid != 0 {
                query_process_name(pid).unwrap_or_default()
            } else {
                String::new()
            };

            Some(ForegroundWindowInfo {
                hwnd: hwnd.0 as isize,
                title,
                process_name,
            })
        }
    }

    /// Returns the raw foreground window `HWND` as `isize` (`0` if none).
    pub fn foreground_hwnd() -> isize {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() || hwnd.0.is_null() {
                0
            } else {
                hwnd.0 as isize
            }
        }
    }

    /// Reads the title text of `hwnd`.
    pub fn window_title(hwnd_raw: isize) -> String {
        if hwnd_raw == 0 {
            return String::new();
        }
        unsafe { read_window_title(HWND(hwnd_raw as *mut c_void)) }
    }

    /// Reads the owning process executable basename (e.g. `"msedge.exe"`) for `hwnd`.
    pub fn window_process_name(hwnd_raw: isize) -> Option<String> {
        if hwnd_raw == 0 {
            return None;
        }
        unsafe {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return None;
            }
            query_process_name(pid)
        }
    }

    /// Reads the Win32 class name for `hwnd`.
    pub fn window_class_name(hwnd_raw: isize) -> Option<String> {
        if hwnd_raw == 0 {
            return None;
        }
        unsafe {
            let mut buf = [0u16; 256];
            let len = GetClassNameW(HWND(hwnd_raw as *mut c_void), &mut buf);
            if len <= 0 {
                None
            } else {
                Some(String::from_utf16_lossy(&buf[..len as usize]))
            }
        }
    }

    /// Reads the Windows `TokenIntegrityLevel` RID for `pid` (e.g. `0x2000` Medium, `0x3000` High).
    pub fn process_integrity_rid(pid: u32) -> Option<u32> {
        if pid == 0 {
            return None;
        }
        unsafe { query_process_integrity_rid(pid) }
    }

    /// Reads the Windows `TokenIntegrityLevel` RID for the process owning `hwnd`.
    /// Returns `(pid, Some(rid))` or `(pid, None)` if token inspection was denied (e.g. UIPI / PPL).
    pub fn window_process_integrity_rid(hwnd_raw: isize) -> (u32, Option<u32>) {
        if hwnd_raw == 0 {
            return (0, None);
        }
        unsafe {
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(HWND(hwnd_raw as *mut c_void), Some(&mut pid));
            if pid == 0 {
                return (0, None);
            }
            (pid, query_process_integrity_rid(pid))
        }
    }

    /// Reads the current WinDive process's `TokenIntegrityLevel` RID.
    pub fn own_integrity_rid() -> Option<u32> {
        unsafe { query_process_integrity_rid(GetCurrentProcessId()) }
    }

    /// Maps a Windows mandatory integrity RID to a human-readable label.
    pub fn integrity_label(rid: Option<u32>) -> &'static str {
        match rid {
            Some(r) if r < 0x1000 => "Untrusted",
            Some(r) if r < 0x2000 => "Low",
            Some(r) if r < 0x2100 => "Medium",
            Some(r) if r < 0x3000 => "Medium+",
            Some(r) if r < 0x4000 => "High",
            Some(_) => "System",
            None => "Unavailable",
        }
    }

    /// Restores focus to the given window handle.
    pub fn restore_foreground_window(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let _ = SetForegroundWindow(HWND(hwnd as *mut c_void));
        }
    }

    /// Focuses a visible top-level window matching `title_or_process` (case-insensitive exact or
    /// substring match against title or process basename). Restores the window if minimized.
    pub fn focus_window(title_or_process: &str) -> std::result::Result<String, String> {
        let needle = title_or_process.trim();
        if needle.is_empty() {
            return Err("Window title or process filter cannot be empty".to_string());
        }

        let own_pid = unsafe { GetCurrentProcessId() };
        let candidates = enumerate_window_candidates();
        let chosen = select_matching_window(&candidates, needle, own_pid)
            .ok_or_else(|| format!("No visible window matching '{needle}' was found"))?;

        let hwnd = HWND(chosen.hwnd as *mut c_void);
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }

            let fg = GetForegroundWindow();
            let fg_tid = if !fg.is_invalid() && !fg.0.is_null() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let cur_tid = GetCurrentThreadId();
            let attached = fg_tid != 0 && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();

            let _ = BringWindowToTop(hwnd);
            let ok = SetForegroundWindow(hwnd).as_bool();

            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }

            if !ok && GetForegroundWindow() != hwnd {
                return Err(format!(
                    "Windows refused SetForegroundWindow for '{}' ({})",
                    chosen.title, chosen.process_name
                ));
            }
        }

        if chosen.process_name.is_empty() {
            Ok(chosen.title.clone())
        } else {
            Ok(format!("{} ({})", chosen.title, chosen.process_name))
        }
    }

    /// Applies `WS_EX_TOOLWINDOW` and `WDA_EXCLUDEFROMCAPTURE` so the WinDive island
    /// stays out of the taskbar/Alt+Tab and is excluded from screen captures.
    pub fn apply_island_window_styles(hwnd_raw: isize) -> Result<()> {
        if hwnd_raw == 0 {
            bail!("Invalid null HWND");
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let new_style = ex_style | (WS_EX_TOOLWINDOW.0 as isize);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);

            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
                .context("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed")?;
        }
        Ok(())
    }

    /// Returns the current cursor coordinates via Win32 `GetCursorPos`.
    pub fn get_cursor_pos() -> (i32, i32) {
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                (pt.x, pt.y)
            } else {
                (0, 0)
            }
        }
    }

    /// Returns the primary display dimensions `(width, height)` via `GetSystemMetrics`.
    pub fn get_primary_screen_size() -> (i32, i32) {
        unsafe {
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            (width, height)
        }
    }

    /// Returns the full multi-monitor virtual desktop geometry `(x, y, width, height)`
    /// via `SM_XVIRTUALSCREEN`, `SM_YVIRTUALSCREEN`, `SM_CXVIRTUALSCREEN`, `SM_CYVIRTUALSCREEN`,
    /// falling back to the primary monitor if virtual dimensions are `<= 0`.
    pub fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw > 0 && vh > 0 {
                (vx, vy, vw, vh)
            } else {
                let (pw, ph) = Self::get_primary_screen_size();
                (0, 0, pw.max(1), ph.max(1))
            }
        }
    }

    /// Returns the system DPI (default 96).
    pub fn get_system_dpi() -> u32 {
        unsafe {
            let dpi = GetDpiForSystem();
            if dpi == 0 {
                96
            } else {
                dpi
            }
        }
    }

    /// Returns the per-monitor DPI for `hwnd`, falling back to `get_system_dpi()`.
    pub fn get_dpi_for_window(hwnd_raw: isize) -> u32 {
        if hwnd_raw == 0 {
            return Self::get_system_dpi();
        }
        unsafe {
            let dpi = GetDpiForWindow(HWND(hwnd_raw as *mut c_void));
            if dpi == 0 {
                Self::get_system_dpi()
            } else {
                dpi
            }
        }
    }

    /// Returns the DPI scale factor (e.g. `1.0`, `1.25`, `1.5`, `2.0`) for `hwnd`.
    pub fn get_scale_factor_for_window(hwnd_raw: isize) -> f64 {
        Self::get_dpi_for_window(hwnd_raw) as f64 / 96.0
    }

    /// Lists up to 20 visible top-level window titles (excluding empty titles and `"WinDive"`).
    pub fn list_visible_windows() -> Vec<String> {
        let mut titles: Vec<String> = Vec::with_capacity(MAX_VISIBLE_WINDOWS);
        unsafe {
            let ptr = (&mut titles as *mut Vec<String>) as isize;
            let _ = EnumWindows(Some(enum_visible_windows_proc), LPARAM(ptr));
        }
        titles
    }

    /// Configures a full-screen click-through, topmost, non-activating overlay window
    /// excluded from screen captures.
    pub fn apply_overlay_window_styles(hwnd_raw: isize) -> Result<()> {
        if hwnd_raw == 0 {
            bail!("Invalid null HWND");
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let overlay_flags = (WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE)
            .0 as isize;

        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | overlay_flags);

            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .context("SetWindowPos(HWND_TOPMOST) failed")?;

            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
                .context("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed")?;
        }
        Ok(())
    }
}

/// Returns the current cursor coordinates via Win32 `GetCursorPos`.
pub fn get_cursor_pos() -> (i32, i32) {
    WindowContext::get_cursor_pos()
}

/// Returns the primary display dimensions `(width, height)` via `GetSystemMetrics`.
pub fn get_primary_screen_size() -> (i32, i32) {
    WindowContext::get_primary_screen_size()
}

/// Returns the full multi-monitor virtual desktop geometry `(x, y, width, height)`.
pub fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    WindowContext::virtual_screen_bounds()
}

/// Focuses a visible top-level window matching `title_or_process`.
pub fn focus_window(title_or_process: &str) -> std::result::Result<String, String> {
    WindowContext::focus_window(title_or_process)
}

/// Lists up to 20 visible top-level window titles (excluding empty titles and `"WinDive"`).
pub fn list_visible_windows() -> Vec<String> {
    WindowContext::list_visible_windows()
}

/// Configures a full-screen click-through, topmost, non-activating overlay window
/// excluded from screen captures.
pub fn apply_overlay_window_styles(hwnd_raw: isize) -> Result<()> {
    WindowContext::apply_overlay_window_styles(hwnd_raw)
}

unsafe fn read_window_title(hwnd: HWND) -> String {
    let mut title_buf = [0u16; 512];
    let title_len = GetWindowTextW(hwnd, &mut title_buf);
    if title_len > 0 {
        String::from_utf16_lossy(&title_buf[..title_len as usize])
    } else {
        String::new()
    }
}

fn push_visible_window_title(titles: &mut Vec<String>, raw_title: &str) -> bool {
    if titles.len() >= MAX_VISIBLE_WINDOWS {
        return false;
    }
    let trimmed = raw_title.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("WinDive")
        || trimmed.eq_ignore_ascii_case("WinDive Overlay")
    {
        return true;
    }
    titles.push(trimmed.to_string());
    titles.len() < MAX_VISIBLE_WINDOWS
}

unsafe extern "system" fn enum_visible_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let titles = &mut *(lparam.0 as *mut Vec<String>);
    if titles.len() >= MAX_VISIBLE_WINDOWS {
        return BOOL(0);
    }

    let mut title_buf = [0u16; 512];
    let title_len = GetWindowTextW(hwnd, &mut title_buf);
    if title_len <= 0 {
        return BOOL(1);
    }

    let raw_title = String::from_utf16_lossy(&title_buf[..title_len as usize]);
    if push_visible_window_title(titles, &raw_title) {
        BOOL(1)
    } else {
        BOOL(0)
    }
}

fn enumerate_window_candidates() -> Vec<WindowCandidate> {
    let mut out = Vec::new();
    unsafe {
        let ptr = (&mut out as *mut Vec<WindowCandidate>) as isize;
        let _ = EnumWindows(Some(enum_window_candidates_proc), LPARAM(ptr));
    }
    out
}

unsafe extern "system" fn enum_window_candidates_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let title = read_window_title(hwnd);
    let trimmed = title.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("WinDive")
        || trimmed.eq_ignore_ascii_case("WinDive Overlay")
    {
        return BOOL(1);
    }
    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let process_name = if pid != 0 {
        query_process_name(pid).unwrap_or_default()
    } else {
        String::new()
    };
    let list = &mut *(lparam.0 as *mut Vec<WindowCandidate>);
    list.push(WindowCandidate {
        hwnd: hwnd.0 as isize,
        pid,
        title: trimmed.to_string(),
        process_name,
        minimized: IsIconic(hwnd).as_bool(),
    });
    BOOL(1)
}

fn select_matching_window<'a>(
    candidates: &'a [WindowCandidate],
    needle: &str,
    own_pid: u32,
) -> Option<&'a WindowCandidate> {
    let q = needle.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_exe = if q.ends_with(".exe") {
        q.clone()
    } else {
        format!("{q}.exe")
    };

    let eligible = |c: &&WindowCandidate| c.pid != own_pid;

    // 1. Exact process or exact title match (prefer non-minimized)
    if let Some(c) = candidates
        .iter()
        .filter(eligible)
        .filter(|c| !c.minimized)
        .find(|c| {
            let p = c.process_name.to_ascii_lowercase();
            let t = c.title.to_ascii_lowercase();
            p == q || p == q_exe || t == q
        })
    {
        return Some(c);
    }

    // 2. Substring match on title or process (prefer non-minimized)
    if let Some(c) = candidates
        .iter()
        .filter(eligible)
        .filter(|c| !c.minimized)
        .find(|c| {
            let p = c.process_name.to_ascii_lowercase();
            let t = c.title.to_ascii_lowercase();
            t.contains(&q) || p.contains(&q)
        })
    {
        return Some(c);
    }

    // 3. Fallback to minimized windows
    candidates.iter().filter(eligible).find(|c| {
        let p = c.process_name.to_ascii_lowercase();
        let t = c.title.to_ascii_lowercase();
        p == q || p == q_exe || t == q || t.contains(&q) || p.contains(&q)
    })
}

pub(crate) unsafe fn query_process_name(pid: u32) -> Option<String> {
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    let res = QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut size,
    );
    let _ = CloseHandle(handle);

    res.ok()?;
    let full_path = String::from_utf16_lossy(&buf[..size as usize]);
    let file_name = Path::new(&full_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&full_path)
        .to_string();
    Some(file_name)
}

unsafe fn query_process_integrity_rid(pid: u32) -> Option<u32> {
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut token = HANDLE::default();
    let open_tok = OpenProcessToken(process, TOKEN_QUERY, &mut token);
    let _ = CloseHandle(process);
    if open_tok.is_err() || token.is_invalid() || token.0.is_null() {
        return None;
    }

    let mut needed: u32 = 0;
    let _ = GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed);
    if needed == 0 {
        let _ = CloseHandle(token);
        return None;
    }

    // 8-byte aligned buffer for TOKEN_MANDATORY_LABEL + SID.
    let word_count = (needed as usize).div_ceil(std::mem::size_of::<u64>());
    let mut buf = vec![0u64; word_count];
    let ok = GetTokenInformation(
        token,
        TokenIntegrityLevel,
        Some(buf.as_mut_ptr() as *mut c_void),
        needed,
        &mut needed,
    )
    .is_ok();
    let _ = CloseHandle(token);
    if !ok {
        return None;
    }

    let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
    let sid = label.Label.Sid;
    if sid.0.is_null() {
        return None;
    }
    let count_ptr = GetSidSubAuthorityCount(sid);
    if count_ptr.is_null() {
        return None;
    }
    let count = *count_ptr;
    if count == 0 {
        return None;
    }
    let rid_ptr = GetSidSubAuthority(sid, (count - 1) as u32);
    if rid_ptr.is_null() {
        return None;
    }
    Some(*rid_ptr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_island_window_styles_rejects_null_hwnd() {
        let err = WindowContext::apply_island_window_styles(0).unwrap_err();
        assert!(err.to_string().contains("null"));
    }

    #[test]
    fn restore_foreground_window_ignores_zero() {
        WindowContext::restore_foreground_window(0);
    }

    #[test]
    fn apply_overlay_window_styles_rejects_null_hwnd() {
        let err = WindowContext::apply_overlay_window_styles(0).unwrap_err();
        assert!(err.to_string().contains("null"));
    }

    #[test]
    fn get_primary_screen_size_returns_positive_dimensions() {
        let (w, h) = WindowContext::get_primary_screen_size();
        assert!(w > 0, "expected positive primary screen width, got {w}");
        assert!(h > 0, "expected positive primary screen height, got {h}");
        assert_eq!(get_primary_screen_size(), (w, h));
    }

    #[test]
    fn virtual_screen_bounds_and_dpi_return_valid_values() {
        let (_vx, _vy, vw, vh) = WindowContext::virtual_screen_bounds();
        assert!(vw > 0);
        assert!(vh > 0);
        assert_eq!(virtual_screen_bounds().2, vw);
        assert!(WindowContext::get_system_dpi() >= 96);
        assert!(WindowContext::get_scale_factor_for_window(0) >= 1.0);
    }

    #[test]
    fn own_integrity_rid_is_readable() {
        let rid = WindowContext::own_integrity_rid().expect("own integrity RID should be readable");
        assert!(rid >= 0x1000, "unexpected low RID: 0x{rid:x}");
        assert_ne!(WindowContext::integrity_label(Some(rid)), "Unavailable");
    }

    #[test]
    fn select_matching_window_prefers_active_exact_and_excludes_own_pid() {
        let candidates = vec![
            WindowCandidate {
                hwnd: 100,
                pid: 42,
                title: "Google Chrome".into(),
                process_name: "chrome.exe".into(),
                minimized: false,
            },
            WindowCandidate {
                hwnd: 200,
                pid: 99,
                title: "Document - Notepad".into(),
                process_name: "notepad.exe".into(),
                minimized: true,
            },
            WindowCandidate {
                hwnd: 300,
                pid: 100,
                title: "New Tab - Google Chrome".into(),
                process_name: "chrome.exe".into(),
                minimized: false,
            },
        ];

        assert_eq!(
            select_matching_window(&candidates, "chrome", 42).map(|c| c.hwnd),
            Some(300)
        );
        assert_eq!(
            select_matching_window(&candidates, "notepad.exe", 42).map(|c| c.hwnd),
            Some(200)
        );
        assert!(select_matching_window(&candidates, "missing", 42).is_none());
    }

    #[test]
    fn list_visible_windows_excludes_empty_and_windive_and_caps_at_20() {
        let windows = WindowContext::list_visible_windows();
        assert!(windows.len() <= MAX_VISIBLE_WINDOWS);
        for title in &windows {
            assert!(!title.trim().is_empty());
            assert!(!title.eq_ignore_ascii_case("WinDive"));
        }

        let mut synthetic = Vec::new();
        assert!(push_visible_window_title(&mut synthetic, ""));
        assert!(push_visible_window_title(&mut synthetic, "   "));
        assert!(push_visible_window_title(&mut synthetic, "WinDive"));
        assert!(push_visible_window_title(&mut synthetic, "windive"));
        assert!(synthetic.is_empty());

        for i in 0..25 {
            let keep_going = push_visible_window_title(&mut synthetic, &format!("App {i}"));
            if i + 1 < MAX_VISIBLE_WINDOWS {
                assert!(keep_going);
            } else {
                assert!(!keep_going);
            }
        }
        assert_eq!(synthetic.len(), MAX_VISIBLE_WINDOWS);
    }
}
