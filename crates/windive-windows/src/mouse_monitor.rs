use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use tokio::sync::Notify;
use windive_core::MouseMonitorState;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThreadId, SetEvent, WaitForSingleObject, INFINITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, MSG, MSLLHOOKSTRUCT,
    WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
};

/// Magic `dwExtraInfo` tag stamped onto all WinDive synthetic `SendInput` events.
/// Kept within 31 bits (`u32`-safe, positive) because Windows `win32k` truncates
/// `SendInput` `dwExtraInfo` to 32 bits when delivering `MSLLHOOKSTRUCT` in `WH_MOUSE_LL`.
pub const WINDIVE_SYNTHETIC_EXTRA_INFO: usize = 0x4956_4501;

pub const TAKEOVER_THRESHOLD_PX: i32 = 80;

const PAUSE_NONE: u8 = 0;
const PAUSE_CLICK: u8 = 1;
const PAUSE_SCROLL: u8 = 2;
const PAUSE_MOVE: u8 = 3;

const REASON_CLICK: &str = "User clicked mouse";
const REASON_SCROLL: &str = "User scrolled mouse";
const REASON_MOVE: &str = "User moved mouse";

/// Lock-free atomic state shared with `LowLevelMouseProc`.
pub(crate) struct HookAtomics {
    pub x: AtomicI32,
    pub y: AtomicI32,
    pub left_down: AtomicBool,
    pub right_down: AtomicBool,
    pub middle_down: AtomicBool,
    pub ai_controlling: AtomicBool,
    pub user_override_active: AtomicBool,
    pub pause_reason_code: AtomicU8,
    pub last_user_event_ms: AtomicU64,
    pub expected_x: AtomicI32,
    pub expected_y: AtomicI32,
    pub has_expected_pos: AtomicBool,
    pub last_synthetic_ms: AtomicU64,
    pub seq: AtomicU64,
    pub hook_active: AtomicBool,
    pub takeover_event_handle: AtomicIsize,
}

impl HookAtomics {
    const fn new() -> Self {
        Self {
            x: AtomicI32::new(0),
            y: AtomicI32::new(0),
            left_down: AtomicBool::new(false),
            right_down: AtomicBool::new(false),
            middle_down: AtomicBool::new(false),
            ai_controlling: AtomicBool::new(false),
            user_override_active: AtomicBool::new(false),
            pause_reason_code: AtomicU8::new(PAUSE_NONE),
            last_user_event_ms: AtomicU64::new(0),
            expected_x: AtomicI32::new(0),
            expected_y: AtomicI32::new(0),
            has_expected_pos: AtomicBool::new(false),
            last_synthetic_ms: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            hook_active: AtomicBool::new(false),
            takeover_event_handle: AtomicIsize::new(0),
        }
    }

    /// Processes one low-level mouse event with zero locks, zero allocations, and zero I/O.
    /// Returns `true` if this event newly triggered user takeover.
    #[inline]
    pub(crate) fn process_mouse_event(
        &self,
        msg: u32,
        pt_x: i32,
        pt_y: i32,
        extra_info: usize,
        now_ms: u64,
    ) -> bool {
        if extra_info == WINDIVE_SYNTHETIC_EXTRA_INFO {
            self.expected_x.store(pt_x, Ordering::Relaxed);
            self.expected_y.store(pt_y, Ordering::Relaxed);
            self.has_expected_pos.store(true, Ordering::Relaxed);
            self.last_synthetic_ms.store(now_ms, Ordering::Relaxed);
            self.x.store(pt_x, Ordering::Relaxed);
            self.y.store(pt_y, Ordering::Relaxed);
            return false;
        }

        let prev_x = self.x.swap(pt_x, Ordering::Relaxed);
        let prev_y = self.y.swap(pt_y, Ordering::Relaxed);
        self.last_user_event_ms.store(now_ms, Ordering::Relaxed);

        match msg {
            WM_LBUTTONDOWN => self.left_down.store(true, Ordering::Relaxed),
            WM_LBUTTONUP => self.left_down.store(false, Ordering::Relaxed),
            WM_RBUTTONDOWN => self.right_down.store(true, Ordering::Relaxed),
            WM_RBUTTONUP => self.right_down.store(false, Ordering::Relaxed),
            WM_MBUTTONDOWN => self.middle_down.store(true, Ordering::Relaxed),
            WM_MBUTTONUP => self.middle_down.store(false, Ordering::Relaxed),
            _ => {}
        }

        let mut triggered_takeover = false;

        if self.ai_controlling.load(Ordering::Acquire) {
            let reason = match msg {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                    Some(PAUSE_CLICK)
                }
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(PAUSE_SCROLL),
                WM_MOUSEMOVE => {
                    let (ref_x, ref_y) = if self.has_expected_pos.load(Ordering::Acquire) {
                        (
                            self.expected_x.load(Ordering::Relaxed),
                            self.expected_y.load(Ordering::Relaxed),
                        )
                    } else {
                        (prev_x, prev_y)
                    };
                    let dx = (pt_x - ref_x).abs();
                    let dy = (pt_y - ref_y).abs();
                    let dist_sq = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                    let thresh_sq = (TAKEOVER_THRESHOLD_PX as i64) * (TAKEOVER_THRESHOLD_PX as i64);
                    if dist_sq > thresh_sq {
                        Some(PAUSE_MOVE)
                    } else {
                        None
                    }
                }
                _ => None,
            };

            if let Some(code) = reason {
                let _ = self.pause_reason_code.compare_exchange(
                    PAUSE_NONE,
                    code,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                if !self.user_override_active.swap(true, Ordering::AcqRel) {
                    triggered_takeover = true;
                }
            }
        }

        self.seq.fetch_add(1, Ordering::Release);

        if triggered_takeover {
            let ev = self.takeover_event_handle.load(Ordering::Acquire);
            if ev != 0 {
                unsafe {
                    let _ = SetEvent(HANDLE(ev as *mut _));
                }
            }
        }

        triggered_takeover
    }

    pub(crate) fn snapshot(&self) -> MouseMonitorState {
        let override_active = self.user_override_active.load(Ordering::Acquire);
        let pause_reason = if override_active {
            match self.pause_reason_code.load(Ordering::Acquire) {
                PAUSE_CLICK => Some(REASON_CLICK.to_string()),
                PAUSE_SCROLL => Some(REASON_SCROLL.to_string()),
                PAUSE_MOVE => Some(REASON_MOVE.to_string()),
                _ => Some(REASON_MOVE.to_string()),
            }
        } else {
            None
        };

        MouseMonitorState {
            x: self.x.load(Ordering::Relaxed),
            y: self.y.load(Ordering::Relaxed),
            left_down: self.left_down.load(Ordering::Relaxed),
            right_down: self.right_down.load(Ordering::Relaxed),
            middle_down: self.middle_down.load(Ordering::Relaxed),
            ai_controlling: self.ai_controlling.load(Ordering::Acquire),
            user_override_active: override_active,
            pause_reason,
            last_user_event_ms: self.last_user_event_ms.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn set_ai_controlling(&self, active: bool) {
        if active {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                self.expected_x.store(pt.x, Ordering::Relaxed);
                self.expected_y.store(pt.y, Ordering::Relaxed);
                self.x.store(pt.x, Ordering::Relaxed);
                self.y.store(pt.y, Ordering::Relaxed);
                self.has_expected_pos.store(true, Ordering::Release);
            }
            self.ai_controlling.store(true, Ordering::Release);
        } else {
            self.ai_controlling.store(false, Ordering::Release);
        }
        self.seq.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn record_synthetic_move(&self, x: i32, y: i32) {
        self.expected_x.store(x, Ordering::Relaxed);
        self.expected_y.store(y, Ordering::Relaxed);
        self.has_expected_pos.store(true, Ordering::Release);
        self.last_synthetic_ms
            .store(unix_now_ms(), Ordering::Relaxed);
    }

    pub(crate) fn clear_user_override(&self) {
        self.user_override_active.store(false, Ordering::Release);
        self.pause_reason_code.store(PAUSE_NONE, Ordering::Release);
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            self.expected_x.store(pt.x, Ordering::Relaxed);
            self.expected_y.store(pt.y, Ordering::Relaxed);
            self.x.store(pt.x, Ordering::Relaxed);
            self.y.store(pt.y, Ordering::Relaxed);
            self.has_expected_pos.store(true, Ordering::Release);
        }
        self.seq.fetch_add(1, Ordering::Release);
    }
}

static HOOK_ATOMICS: HookAtomics = HookAtomics::new();

#[inline]
fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

unsafe extern "system" fn low_level_mouse_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode >= 0 && lparam.0 != 0 {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        HOOK_ATOMICS.process_mouse_event(
            wparam.0 as u32,
            ms.pt.x,
            ms.pt.y,
            ms.dwExtraInfo,
            unix_now_ms(),
        );
    }
    CallNextHookEx(None, ncode, wparam, lparam)
}

struct HookThreadHandles {
    thread_id: Arc<AtomicU32>,
    hook_thread: Option<JoinHandle<()>>,
    notifier_stop: Arc<AtomicBool>,
    notifier_thread: Option<JoinHandle<()>>,
    event_handle: isize,
}

/// Real-time Win32 `WH_MOUSE_LL` physical-vs-synthetic mouse monitor.
pub struct MouseMonitor {
    inner: Mutex<Option<HookThreadHandles>>,
    takeover_notify: Arc<Notify>,
}

impl Default for MouseMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl MouseMonitor {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
            takeover_notify: Arc::new(Notify::new()),
        }
    }

    /// Returns a process-wide shared `MouseMonitor` instance.
    pub fn global() -> &'static MouseMonitor {
        static GLOBAL: OnceLock<MouseMonitor> = OnceLock::new();
        GLOBAL.get_or_init(MouseMonitor::new)
    }

    /// Starts the dedicated Win32 message-loop thread and installs `WH_MOUSE_LL`.
    pub fn start(&self) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("MouseMonitor mutex poisoned"))?;
        if guard.is_some() {
            return Ok(());
        }

        // Seed initial cursor coordinates.
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            HOOK_ATOMICS.x.store(pt.x, Ordering::Relaxed);
            HOOK_ATOMICS.y.store(pt.y, Ordering::Relaxed);
        }

        // Create an auto-reset Win32 event so LowLevelMouseProc can wake the Notify
        // bridge thread without acquiring any Rust mutex or allocating.
        let ev_handle = unsafe { CreateEventW(None, false, false, None) }?;
        let ev_raw = ev_handle.0 as isize;
        HOOK_ATOMICS
            .takeover_event_handle
            .store(ev_raw, Ordering::Release);

        let notifier_stop = Arc::new(AtomicBool::new(false));
        let notifier_stop_clone = Arc::clone(&notifier_stop);
        let notify_clone = Arc::clone(&self.takeover_notify);
        let notifier_thread = std::thread::Builder::new()
            .name("windive-mouse-notify".into())
            .spawn(move || {
                let handle = HANDLE(ev_raw as *mut _);
                while !notifier_stop_clone.load(Ordering::Acquire) {
                    let _ = unsafe { WaitForSingleObject(handle, INFINITE) };
                    if notifier_stop_clone.load(Ordering::Acquire) {
                        break;
                    }
                    notify_clone.notify_waiters();
                }
            })?;

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32>>();
        let thread_id_holder = Arc::new(AtomicU32::new(0));
        let thread_id_clone = Arc::clone(&thread_id_holder);

        let hook_thread = std::thread::Builder::new()
            .name("windive-mouse-hook".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                thread_id_clone.store(tid, Ordering::Release);

                let hook: HHOOK = match SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(low_level_mouse_proc),
                    HMODULE(std::ptr::null_mut()),
                    0,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(
                            "SetWindowsHookExW(WH_MOUSE_LL) failed: {e}"
                        )));
                        return;
                    }
                };

                HOOK_ATOMICS.hook_active.store(true, Ordering::Release);
                let _ = ready_tx.send(Ok(tid));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                HOOK_ATOMICS.hook_active.store(false, Ordering::Release);
                let _ = UnhookWindowsHookEx(hook);
            })?;

        match ready_rx.recv() {
            Ok(Ok(_tid)) => {
                *guard = Some(HookThreadHandles {
                    thread_id: thread_id_holder,
                    hook_thread: Some(hook_thread),
                    notifier_stop,
                    notifier_thread: Some(notifier_thread),
                    event_handle: ev_raw,
                });
                Ok(())
            }
            Ok(Err(err)) => {
                notifier_stop.store(true, Ordering::Release);
                unsafe {
                    let _ = SetEvent(HANDLE(ev_raw as *mut _));
                }
                let _ = notifier_thread.join();
                let _ = hook_thread.join();
                HOOK_ATOMICS.takeover_event_handle.store(0, Ordering::Release);
                unsafe {
                    let _ = CloseHandle(HANDLE(ev_raw as *mut _));
                }
                Err(err)
            }
            Err(_) => {
                notifier_stop.store(true, Ordering::Release);
                unsafe {
                    let _ = SetEvent(HANDLE(ev_raw as *mut _));
                }
                let _ = notifier_thread.join();
                let _ = hook_thread.join();
                HOOK_ATOMICS.takeover_event_handle.store(0, Ordering::Release);
                unsafe {
                    let _ = CloseHandle(HANDLE(ev_raw as *mut _));
                }
                bail!("Mouse hook thread exited before initialization");
            }
        }
    }

    /// Stops the mouse hook thread and cleans up resources.
    pub fn stop(&self) {
        let handles_opt = self.inner.lock().ok().and_then(|mut g| g.take());
        let Some(mut handles) = handles_opt else {
            return;
        };

        let tid = handles.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = handles.hook_thread.take() {
            let _ = t.join();
        }

        handles.notifier_stop.store(true, Ordering::Release);
        if handles.event_handle != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(handles.event_handle as *mut _));
            }
        }
        if let Some(t) = handles.notifier_thread.take() {
            let _ = t.join();
        }

        HOOK_ATOMICS.takeover_event_handle.store(0, Ordering::Release);
        if handles.event_handle != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(handles.event_handle as *mut _));
            }
        }
    }

    pub fn snapshot(&self) -> MouseMonitorState {
        HOOK_ATOMICS.snapshot()
    }

    pub fn sequence(&self) -> u64 {
        HOOK_ATOMICS.seq.load(Ordering::Acquire)
    }

    pub fn set_ai_controlling(&self, active: bool) {
        HOOK_ATOMICS.set_ai_controlling(active);
    }

    pub fn record_synthetic_move(&self, x: i32, y: i32) {
        HOOK_ATOMICS.record_synthetic_move(x, y);
    }

    pub fn is_user_override_active(&self) -> bool {
        HOOK_ATOMICS.user_override_active.load(Ordering::Acquire)
    }

    pub fn clear_user_override(&self) {
        HOOK_ATOMICS.clear_user_override();
    }

    /// Returns a `Notify` handle signaled whenever physical user takeover triggers.
    pub fn subscribe(&self) -> Arc<Notify> {
        Arc::clone(&self.takeover_notify)
    }
}

impl Drop for MouseMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Lock-free query for whether the global `WH_MOUSE_LL` hook thread is running.
pub fn is_hook_running() -> bool {
    HOOK_ATOMICS.hook_active.load(Ordering::Acquire)
}

/// Lock-free query for whether physical user takeover is active.
pub fn is_global_user_override_active() -> bool {
    HOOK_ATOMICS.user_override_active.load(Ordering::Acquire)
}

/// Records the expected synthetic cursor coordinate before calling `SendInput`.
pub fn record_global_synthetic_move(x: i32, y: i32) {
    HOOK_ATOMICS.record_synthetic_move(x, y);
}

/// Toggles global AI control state on the lock-free hook atomics.
pub fn set_global_ai_controlling(active: bool) {
    HOOK_ATOMICS.set_ai_controlling(active);
}

/// Clears global user override state.
pub fn clear_global_user_override() {
    HOOK_ATOMICS.clear_user_override();
}

/// Returns a snapshot of the global mouse monitor state.
pub fn global_mouse_snapshot() -> MouseMonitorState {
    HOOK_ATOMICS.snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_events_are_ignored_and_never_trigger_takeover() {
        let atomics = HookAtomics::new();
        atomics.set_ai_controlling(true);

        // Large synthetic move + synthetic click must NEVER trigger takeover.
        let triggered = atomics.process_mouse_event(
            WM_MOUSEMOVE,
            1200,
            700,
            WINDIVE_SYNTHETIC_EXTRA_INFO,
            1000,
        );
        assert!(!triggered);
        assert!(!atomics.user_override_active.load(Ordering::Acquire));
        assert_eq!(atomics.expected_x.load(Ordering::Relaxed), 1200);
        assert_eq!(atomics.expected_y.load(Ordering::Relaxed), 700);

        let triggered_click = atomics.process_mouse_event(
            WM_LBUTTONDOWN,
            1200,
            700,
            WINDIVE_SYNTHETIC_EXTRA_INFO,
            1005,
        );
        assert!(!triggered_click);
        assert!(!atomics.user_override_active.load(Ordering::Acquire));
    }

    #[test]
    fn physical_displacement_above_threshold_triggers_takeover() {
        let atomics = HookAtomics::new();
        atomics.set_ai_controlling(true);
        atomics.record_synthetic_move(500, 500);

        // Small physical jitter (<= TAKEOVER_THRESHOLD_PX) does not trigger takeover.
        let small = atomics.process_mouse_event(WM_MOUSEMOVE, 505, 505, 0, 2000);
        assert!(!small);
        assert!(!atomics.user_override_active.load(Ordering::Acquire));

        // Large physical move (> TAKEOVER_THRESHOLD_PX) triggers takeover immediately.
        let large = atomics.process_mouse_event(WM_MOUSEMOVE, 600, 500, 0, 2010);
        assert!(large);
        let snap = atomics.snapshot();
        assert!(snap.user_override_active);
        assert_eq!(snap.pause_reason.as_deref(), Some(REASON_MOVE));
        assert_eq!(snap.x, 600);
        assert_eq!(snap.y, 500);

        atomics.clear_user_override();
        assert!(!atomics.snapshot().user_override_active);
        assert!(atomics.snapshot().pause_reason.is_none());
    }

    #[test]
    fn physical_click_or_scroll_triggers_takeover_and_tracks_buttons() {
        let atomics = HookAtomics::new();
        atomics.set_ai_controlling(true);
        atomics.record_synthetic_move(400, 400);

        let triggered = atomics.process_mouse_event(WM_RBUTTONDOWN, 400, 400, 0, 3000);
        assert!(triggered);
        let snap = atomics.snapshot();
        assert!(snap.user_override_active);
        assert!(snap.right_down);
        assert_eq!(snap.pause_reason.as_deref(), Some(REASON_CLICK));

        atomics.process_mouse_event(WM_RBUTTONUP, 400, 400, 0, 3050);
        assert!(!atomics.snapshot().right_down);

        atomics.clear_user_override();
        let scroll_triggered = atomics.process_mouse_event(WM_MOUSEWHEEL, 400, 400, 0, 3100);
        assert!(scroll_triggered);
        assert_eq!(
            atomics.snapshot().pause_reason.as_deref(),
            Some(REASON_SCROLL)
        );
    }

    #[test]
    fn mouse_monitor_start_and_drop_lifecycle_succeeds() {
        let monitor = MouseMonitor::new();
        monitor.start().expect("WH_MOUSE_LL should install cleanly");
        assert!(is_hook_running());
        let seq_before = monitor.sequence();
        monitor.set_ai_controlling(true);
        assert!(monitor.sequence() > seq_before);
        monitor.set_ai_controlling(false);
        monitor.stop();
        assert!(!is_hook_running());
    }
}
