use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, MapVirtualKeyExW, MapVirtualKeyW, SendInput, VkKeyScanExW, HKL, INPUT,
    INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_0, VK_1, VK_2, VK_3, VK_4,
    VK_5, VK_6, VK_7, VK_8, VK_9, VK_A, VK_ADD, VK_APPS, VK_B, VK_BACK, VK_C, VK_CAPITAL,
    VK_CONTROL, VK_D, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_E, VK_END, VK_ESCAPE, VK_F,
    VK_F1, VK_F10, VK_F11, VK_F12, VK_F13, VK_F14, VK_F15, VK_F16, VK_F17, VK_F18, VK_F19,
    VK_F2, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8,
    VK_F9, VK_G, VK_H, VK_HOME, VK_I, VK_INSERT, VK_J, VK_K, VK_L, VK_LCONTROL, VK_LEFT, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_M, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    VK_MEDIA_STOP, VK_MENU, VK_MULTIPLY, VK_N, VK_NEXT, VK_NUMLOCK, VK_NUMPAD0, VK_NUMPAD1,
    VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7, VK_NUMPAD8,
    VK_NUMPAD9, VK_O, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7,
    VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_P, VK_PAUSE, VK_PRIOR, VK_Q, VK_R,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SCROLL, VK_SHIFT,
    VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_T, VK_TAB, VK_U, VK_UP, VK_V, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP, VK_W, VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
};

use crate::mouse_monitor::{
    is_global_user_override_active, is_hook_running, record_global_synthetic_move,
    WINDIVE_SYNTHETIC_EXTRA_INFO,
};
use crate::window_ctx::WindowContext;

const GLIDE_JUMP_DISTANCE_PX: f64 = 2.0;
const GLIDE_MIN_DURATION_MS: f64 = 150.0;
const GLIDE_MAX_DURATION_MS: f64 = 320.0;
const GLIDE_DISTANCE_SCALE_PX: f64 = 1400.0;
const GLIDE_FRAME_INTERVAL: Duration = Duration::from_millis(16);
const TAKEOVER_THRESHOLD_PX: f64 = 85.0;

const ARC_MIN_DISTANCE_PX: f64 = 12.0;
const ARC_MAX_DEFLECTION_PX: f64 = 32.0;
const ARC_SLOPE: f64 = 0.045;
const ARC_DISTANCE_SOFTENER_PX: f64 = 60.0;

/// Flash-Hogan minimum-jerk easing polynomial `10t^3 - 15t^4 + 6t^5`, clamped to `[0.0, 1.0]`.
pub fn minimum_jerk(t: f64) -> f64 {
    if t.is_nan() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let t2 = t * t;
    let t3 = t2 * t;
    let s = t3 * (10.0 + t * (-15.0 + 6.0 * t));
    s.clamp(0.0, 1.0)
}

/// Normalizes a physical virtual-screen pixel `(sx, sy)` into `0..=65535` for
/// `SendInput` with `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.
#[inline]
pub fn to_virtualdesk_absolute(
    sx: i32,
    sy: i32,
    virt_x: i32,
    virt_y: i32,
    virt_w: i32,
    virt_h: i32,
) -> (i32, i32) {
    let denom_x = (virt_w as i64 - 1).max(1);
    let denom_y = (virt_h as i64 - 1).max(1);
    let nx = (sx as i64 - virt_x as i64) * 65535 / denom_x;
    let ny = (sy as i64 - virt_y as i64) * 65535 / denom_y;
    (nx.clamp(0, 65535) as i32, ny.clamp(0, 65535) as i32)
}

#[derive(Debug, Default)]
struct HeldInputsState {
    held_vks: Vec<VIRTUAL_KEY>,
    held_mouse_ups: Vec<MOUSE_EVENT_FLAGS>,
}

impl HeldInputsState {
    fn push_key(&mut self, vk: VIRTUAL_KEY) {
        if !self.held_vks.contains(&vk) {
            self.held_vks.push(vk);
        }
    }

    fn remove_key(&mut self, vk: VIRTUAL_KEY) {
        self.held_vks.retain(|&k| k != vk);
    }

    fn push_mouse_up(&mut self, up_flag: MOUSE_EVENT_FLAGS) {
        if !self.held_mouse_ups.contains(&up_flag) {
            self.held_mouse_ups.push(up_flag);
        }
    }

    fn remove_mouse_up(&mut self, up_flag: MOUSE_EVENT_FLAGS) {
        self.held_mouse_ups.retain(|&f| f != up_flag);
    }

    fn drain_release_inputs(&mut self) -> Vec<INPUT> {
        let mut inputs = Vec::new();
        for flag in self.held_mouse_ups.drain(..).rev() {
            inputs.push(mouse_input(flag.0, 0));
        }
        for vk in self.held_vks.drain(..).rev() {
            inputs.push(key_input(vk, true));
        }
        inputs
    }
}

fn held_inputs() -> &'static Mutex<HeldInputsState> {
    static HELD: OnceLock<Mutex<HeldInputsState>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HeldInputsState::default()))
}

/// RAII guard that releases all held keys and mouse buttons on drop.
pub struct HeldInputGuard;

impl Drop for HeldInputGuard {
    fn drop(&mut self) {
        let _ = InputController::release_all_held_inputs();
    }
}

pub struct InputController;

impl InputController {
    /// Glides the cursor smoothly from its current position to `(target_x, target_y)` along
    /// a subtle quadratic Bezier arc with minimum-jerk velocity pacing using `SendInput`
    /// (`MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`) tagged with
    /// `WINDIVE_SYNTHETIC_EXTRA_INFO`.
    ///
    /// Returns `Ok(true)` if the cursor landed on the target, or `Ok(false)` immediately if
    /// physical mouse movement/takeover indicates the user took over control.
    pub fn glide_to<F>(target_x: i32, target_y: i32, on_step: F) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        Self::glide_to_cancellable(target_x, target_y, None, on_step)
    }

    /// Cancel-aware variant of [`InputController::glide_to`].
    pub fn glide_to_cancellable<F>(
        target_x: i32,
        target_y: i32,
        cancel: Option<&AtomicBool>,
        mut on_step: F,
    ) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        if should_abort_glide(cancel) {
            let _ = Self::release_all_held_inputs();
            return Ok(false);
        }

        let start = read_cursor_pos()?;
        let start_f = (start.0 as f64, start.1 as f64);
        let target_f = (target_x as f64, target_y as f64);
        let distance = (target_f.0 - start_f.0).hypot(target_f.1 - start_f.1);

        let virt_bounds = WindowContext::virtual_screen_bounds();
        let duration_ms = glide_duration_ms(distance);
        if duration_ms <= 0.0 {
            send_synthetic_move(target_x, target_y, virt_bounds)?;
            on_step(target_x, target_y, 0.0);
            return Ok(true);
        }

        let control = choose_arc_control_point(start_f, target_f, distance, Some(virt_bounds));
        let duration = Duration::from_secs_f64(duration_ms / 1000.0);
        let started_at = Instant::now();
        let mut last_placed = start;
        let mut prev_f = start_f;

        on_step(start.0, start.1, 0.0);

        loop {
            let elapsed_now = started_at.elapsed();
            if elapsed_now < duration {
                std::thread::sleep((duration - elapsed_now).min(GLIDE_FRAME_INTERVAL));
            }

            if should_abort_glide(cancel) || (!is_hook_running() && user_moved_cursor(last_placed)?) {
                let _ = Self::release_all_held_inputs();
                return Ok(false);
            }

            let elapsed = started_at.elapsed();
            if elapsed >= duration {
                send_synthetic_move(target_x, target_y, virt_bounds)?;
                on_step(target_x, target_y, 0.0);
                return Ok(true);
            }

            let tau = (elapsed.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0);
            let s = minimum_jerk(tau);
            let cur_f = evaluate_quadratic_arc(start_f, control, target_f, s);
            let ix = cur_f.0.round() as i32;
            let iy = cur_f.1.round() as i32;
            let lean_rad = compute_lean_rad(prev_f, cur_f);

            send_synthetic_move(ix, iy, virt_bounds)?;
            last_placed = (ix, iy);
            prev_f = cur_f;
            on_step(ix, iy, lean_rad);
        }
    }

    /// Instantly moves the cursor via `SendInput` (`MOUSEEVENTF_VIRTUALDESK`) tagged with
    /// `WINDIVE_SYNTHETIC_EXTRA_INFO`.
    pub fn move_cursor_instant(x: i32, y: i32) -> Result<()> {
        let virt_bounds = WindowContext::virtual_screen_bounds();
        send_synthetic_move(x, y, virt_bounds)
    }

    /// Glides to `(x, y)` and, only if the cursor arrived without user takeover,
    /// dispatches the requested mouse click (or double-click) via `SendInput`.
    pub fn click_with_glide<F>(
        x: i32,
        y: i32,
        button: &str,
        double_click: bool,
        on_step: F,
    ) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        Self::click_with_glide_cancellable(x, y, button, double_click, None, on_step)
    }

    /// Cancel-aware variant of [`InputController::click_with_glide`].
    pub fn click_with_glide_cancellable<F>(
        x: i32,
        y: i32,
        button: &str,
        double_click: bool,
        cancel: Option<&AtomicBool>,
        on_step: F,
    ) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        let (down_flag, up_flag) = mouse_button_flags(button)?;
        if !Self::glide_to_cancellable(x, y, cancel, on_step)? {
            return Ok(false);
        }
        if should_abort_glide(cancel) {
            return Ok(false);
        }

        let mut inputs = vec![
            mouse_input(down_flag.0, 0),
            mouse_input(up_flag.0, 0),
        ];
        if double_click {
            inputs.push(mouse_input(down_flag.0, 0));
            inputs.push(mouse_input(up_flag.0, 0));
        }

        send_inputs(&inputs)?;
        Ok(true)
    }

    /// Glides to `(from_x, from_y)`, holds the left mouse button down, glides to
    /// `(to_x, to_y)`, and always releases the left mouse button before returning.
    pub fn drag_with_glide<F>(
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        on_step: F,
    ) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        Self::drag_with_glide_cancellable(from_x, from_y, to_x, to_y, None, on_step)
    }

    /// Cancel-aware variant of [`InputController::drag_with_glide`] that tracks the held
    /// mouse button so abort/takeover/drop never leaves `LEFTDOWN` stuck.
    pub fn drag_with_glide_cancellable<F>(
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        cancel: Option<&AtomicBool>,
        mut on_step: F,
    ) -> Result<bool>
    where
        F: FnMut(i32, i32, f64),
    {
        if !Self::glide_to_cancellable(from_x, from_y, cancel, &mut on_step)? {
            return Ok(false);
        }
        if should_abort_glide(cancel) {
            return Ok(false);
        }

        send_inputs(&[mouse_input(MOUSEEVENTF_LEFTDOWN.0, 0)])?;
        if let Ok(mut held) = held_inputs().lock() {
            held.push_mouse_up(MOUSEEVENTF_LEFTUP);
        }

        std::thread::sleep(Duration::from_millis(25));

        let drag_res = Self::glide_to_cancellable(to_x, to_y, cancel, &mut on_step);
        if matches!(drag_res, Ok(true)) {
            std::thread::sleep(Duration::from_millis(20));
        }

        if let Ok(mut held) = held_inputs().lock() {
            held.remove_mouse_up(MOUSEEVENTF_LEFTUP);
        }
        let release_res = send_inputs(&[mouse_input(MOUSEEVENTF_LEFTUP.0, 0)]);
        let arrived = drag_res?;
        release_res?;
        Ok(arrived)
    }

    /// Moves the cursor to `(x, y)` and performs a mouse click (or double click).
    pub fn click(x: i32, y: i32, button: &str, double_click: bool) -> Result<()> {
        if !Self::click_with_glide(x, y, button, double_click, |_, _, _| {})? {
            bail!("Cursor glide interrupted by user mouse movement or takeover");
        }
        Ok(())
    }

    /// Scrolls the mouse wheel by `delta` (positive = up, negative = down; 120 = 1 notch).
    pub fn scroll(delta: i32) -> Result<()> {
        let inputs = [mouse_input(MOUSEEVENTF_WHEEL.0, delta as u32)];
        send_inputs(&inputs)
    }

    /// Types arbitrary multiline Unicode text via `SendInput`.
    /// Converts `\r\n` / `\n` to `VK_RETURN` and `\t` to `VK_TAB`, and sends each character /
    /// UTF-16 surrogate pair individually with inter-key pacing so WinUI 3 / TSF targets
    /// (such as Windows 11 Notepad) do not drop or coalesce `VK_PACKET` events.
    pub fn type_text(text: &str) -> Result<()> {
        if !Self::type_text_cancellable(text, None)? {
            let snap = crate::mouse_monitor::global_mouse_snapshot();
            bail!(
                "Text typing interrupted by user takeover or cancel ({})",
                snap.pause_reason.as_deref().unwrap_or("cancelled")
            );
        }
        Ok(())
    }

    /// Cancel-aware variant of [`InputController::type_text`].
    /// Returns `Ok(true)` if all characters were sent, or `Ok(false)` if interrupted.
    pub fn type_text_cancellable(text: &str, cancel: Option<&AtomicBool>) -> Result<bool> {
        if text.is_empty() {
            return Ok(true);
        }

        let chunks = build_type_text_chunks(text);
        let mut shift_down = false;
        for (chunk_inputs, delay_ms) in chunks {
            if should_abort_glide(cancel) {
                if shift_down {
                    let _ = send_inputs(&[key_input(VK_LSHIFT, true)]);
                }
                let _ = Self::release_all_held_inputs();
                return Ok(false);
            }
            if chunk_inputs.len() == 1 && chunk_inputs[0].r#type == INPUT_KEYBOARD {
                unsafe {
                    if chunk_inputs[0].Anonymous.ki.wVk == VK_LSHIFT {
                        shift_down = !chunk_inputs[0]
                            .Anonymous
                            .ki
                            .dwFlags
                            .contains(KEYEVENTF_KEYUP);
                    }
                }
            }
            send_inputs(&chunk_inputs)?;
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
        }
        Ok(true)
    }

    /// Presses and releases `key` while holding `modifiers` (e.g. `press_key("s", &["ctrl"])`).
    pub fn press_key(key: &str, modifiers: &[String]) -> Result<()> {
        let mut seq = Vec::with_capacity(modifiers.len() + 1);
        for m in modifiers {
            if !m.trim().is_empty() {
                seq.push(m.clone());
            }
        }
        seq.push(key.to_string());
        Self::send_shortcut(&seq)
    }

    /// Holds a key down and records it for automatic cleanup on cancel/takeover/drop.
    pub fn key_down(key: &str) -> Result<()> {
        let vk = map_key_to_vk(key)?;
        send_inputs(&[key_input(vk, false)])?;
        if let Ok(mut held) = held_inputs().lock() {
            held.push_key(vk);
        }
        Ok(())
    }

    /// Releases a held key and removes it from held-input tracking.
    pub fn key_up(key: &str) -> Result<()> {
        let vk = map_key_to_vk(key)?;
        if let Ok(mut held) = held_inputs().lock() {
            held.remove_key(vk);
        }
        send_inputs(&[key_input(vk, true)])
    }

    /// Releases any held keys (`KeyDown`) and held mouse buttons (`Drag`) in reverse order.
    pub fn release_all_held_inputs() -> Result<()> {
        let inputs = {
            let Ok(mut held) = held_inputs().lock() else {
                return Ok(());
            };
            held.drain_release_inputs()
        };
        if inputs.is_empty() {
            return Ok(());
        }
        send_inputs(&inputs)
    }

    /// Sends a keyboard shortcut with phased modifier-down / main-key / modifier-up timing
    /// and hardware scan codes so WinUI 3 / Chromium / desktop apps reliably register modifiers.
    pub fn send_shortcut(keys: &[String]) -> Result<()> {
        if keys.is_empty() {
            bail!("Shortcut key list cannot be empty");
        }

        let mut vks = Vec::with_capacity(keys.len());
        for key in keys {
            let vk = map_key_to_vk(key)?;
            vks.push(vk);
        }

        let phases = build_shortcut_phases(&vks);
        if phases.modifier_downs.is_empty() {
            send_inputs(&[phases.main_down])?;
            std::thread::sleep(Duration::from_millis(8));
            send_inputs(&[phases.main_up])?;
            return Ok(());
        }

        send_inputs(&phases.modifier_downs)?;
        std::thread::sleep(Duration::from_millis(12));

        let main_res = (|| -> Result<()> {
            send_inputs(&[phases.main_down])?;
            std::thread::sleep(Duration::from_millis(10));
            send_inputs(&[phases.main_up])?;
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        })();

        let release_res = send_inputs(&phases.modifier_ups);
        main_res?;
        release_res
    }
}

/// Module-level alias for [`InputController::glide_to`].
pub fn glide_to<F>(target_x: i32, target_y: i32, on_step: F) -> Result<bool>
where
    F: FnMut(i32, i32, f64),
{
    InputController::glide_to(target_x, target_y, on_step)
}

/// Module-level alias for [`InputController::click_with_glide`].
pub fn click_with_glide<F>(
    x: i32,
    y: i32,
    button: &str,
    double_click: bool,
    on_step: F,
) -> Result<bool>
where
    F: FnMut(i32, i32, f64),
{
    InputController::click_with_glide(x, y, button, double_click, on_step)
}

/// Module-level alias for [`InputController::drag_with_glide`].
pub fn drag_with_glide<F>(
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
    on_step: F,
) -> Result<bool>
where
    F: FnMut(i32, i32, f64),
{
    InputController::drag_with_glide(from_x, from_y, to_x, to_y, on_step)
}

fn should_abort_glide(cancel: Option<&AtomicBool>) -> bool {
    is_global_user_override_active()
        || cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn send_synthetic_move(x: i32, y: i32, virt_bounds: (i32, i32, i32, i32)) -> Result<()> {
    let (vx, vy, vw, vh) = virt_bounds;
    let (dx, dy) = to_virtualdesk_absolute(x, y, vx, vy, vw, vh);
    record_global_synthetic_move(x, y);
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: WINDIVE_SYNTHETIC_EXTRA_INFO,
            },
        },
    };
    send_inputs(&[input])
}

fn read_cursor_pos() -> Result<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt)?;
    }
    Ok((pt.x, pt.y))
}

fn user_moved_cursor(last_placed: (i32, i32)) -> Result<bool> {
    let actual = read_cursor_pos()?;
    let drift = ((actual.0 - last_placed.0) as f64).hypot((actual.1 - last_placed.1) as f64);
    Ok(drift > TAKEOVER_THRESHOLD_PX)
}

fn glide_duration_ms(distance: f64) -> f64 {
    if !distance.is_finite() || distance <= GLIDE_JUMP_DISTANCE_PX {
        return 0.0;
    }
    let ratio = (distance / GLIDE_DISTANCE_SCALE_PX).clamp(0.0, 1.0);
    (GLIDE_MIN_DURATION_MS + (GLIDE_MAX_DURATION_MS - GLIDE_MIN_DURATION_MS) * ratio)
        .clamp(GLIDE_MIN_DURATION_MS, GLIDE_MAX_DURATION_MS)
}

fn desired_arc_deflection(distance: f64) -> f64 {
    if !distance.is_finite() || distance <= ARC_MIN_DISTANCE_PX {
        return 0.0;
    }
    let raw = ARC_SLOPE
        * (distance - ARC_MIN_DISTANCE_PX)
        * (distance / (distance + ARC_DISTANCE_SOFTENER_PX));
    raw.clamp(0.0, ARC_MAX_DEFLECTION_PX)
}

fn choose_arc_control_point(
    start: (f64, f64),
    target: (f64, f64),
    distance: f64,
    virt_bounds: Option<(i32, i32, i32, i32)>,
) -> (f64, f64) {
    let mid = (0.5 * (start.0 + target.0), 0.5 * (start.1 + target.1));
    let deflection = desired_arc_deflection(distance);
    if deflection <= 0.0 || distance <= 1e-9 {
        return mid;
    }

    let ux = (target.0 - start.0) / distance;
    let uy = (target.1 - start.1) / distance;
    let n_a = (-uy, ux);
    let n_b = (uy, -ux);

    let (primary, secondary) = if (n_a.1 - n_b.1).abs() > 1e-9 {
        if n_a.1 < n_b.1 {
            (n_a, n_b)
        } else {
            (n_b, n_a)
        }
    } else if n_a.0 >= n_b.0 {
        (n_a, n_b)
    } else {
        (n_b, n_a)
    };

    let chosen_normal = if let Some((vx, vy, vw, vh)) = virt_bounds {
        let in_virt = |p: (f64, f64)| {
            p.0 >= vx as f64
                && p.0 < (vx + vw) as f64
                && p.1 >= vy as f64
                && p.1 < (vy + vh) as f64
        };
        if in_virt(start) && in_virt(target) {
            let peak_primary = (
                mid.0 + deflection * primary.0,
                mid.1 + deflection * primary.1,
            );
            let peak_secondary = (
                mid.0 + deflection * secondary.0,
                mid.1 + deflection * secondary.1,
            );
            if in_virt(peak_primary) {
                Some(primary)
            } else if in_virt(peak_secondary) {
                Some(secondary)
            } else {
                None
            }
        } else {
            Some(primary)
        }
    } else {
        Some(primary)
    };

    match chosen_normal {
        Some(n) => (mid.0 + 2.0 * deflection * n.0, mid.1 + 2.0 * deflection * n.1),
        None => mid,
    }
}

fn evaluate_quadratic_arc(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    s: f64,
) -> (f64, f64) {
    let omt = 1.0 - s;
    let w0 = omt * omt;
    let w1 = 2.0 * omt * s;
    let w2 = s * s;
    (
        w0 * p0.0 + w1 * p1.0 + w2 * p2.0,
        w0 * p0.1 + w1 * p1.1 + w2 * p2.1,
    )
}

fn compute_lean_rad(prev: (f64, f64), curr: (f64, f64)) -> f64 {
    0.13 * ((prev.0 - curr.0 + 0.25 * (curr.1 - prev.1)) / 38.0).tanh()
}

fn mouse_button_flags(button: &str) -> Result<(MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS)> {
    match button.to_ascii_lowercase().as_str() {
        "" | "left" => Ok((MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)),
        "right" => Ok((MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)),
        "middle" => Ok((MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP)),
        other => bail!("Unsupported mouse button: {other}"),
    }
}

fn mouse_input(dw_flags: u32, mouse_data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: MOUSE_EVENT_FLAGS(dw_flags),
                time: 0,
                dwExtraInfo: WINDIVE_SYNTHETIC_EXTRA_INFO,
            },
        },
    }
}

fn is_extended_vk(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_RCONTROL
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
            | VK_APPS
            | VK_INSERT
            | VK_DELETE
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_SNAPSHOT
            | VK_DIVIDE
            | VK_NUMLOCK
            | VK_VOLUME_MUTE
            | VK_VOLUME_DOWN
            | VK_VOLUME_UP
            | VK_MEDIA_NEXT_TRACK
            | VK_MEDIA_PREV_TRACK
            | VK_MEDIA_STOP
            | VK_MEDIA_PLAY_PAUSE
    )
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: WINDIVE_SYNTHETIC_EXTRA_INFO,
            },
        },
    }
}

struct ShortcutPhases {
    modifier_downs: Vec<INPUT>,
    main_down: INPUT,
    main_up: INPUT,
    modifier_ups: Vec<INPUT>,
}

fn build_shortcut_phases(vks: &[VIRTUAL_KEY]) -> ShortcutPhases {
    let (&main_vk, modifiers) = vks.split_last().expect("vks is non-empty");
    let modifier_downs = modifiers.iter().map(|&vk| key_input(vk, false)).collect();
    let modifier_ups = modifiers.iter().rev().map(|&vk| key_input(vk, true)).collect();
    ShortcutPhases {
        modifier_downs,
        main_down: key_input(main_vk, false),
        main_up: key_input(main_vk, true),
        modifier_ups,
    }
}

fn active_foreground_hkl() -> HKL {
    unsafe {
        let fg = GetForegroundWindow();
        let tid = if !fg.is_invalid() && !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let hkl = GetKeyboardLayout(tid);
        if hkl.0.is_null() {
            GetKeyboardLayout(0)
        } else {
            hkl
        }
    }
}

/// Resolves an ASCII printable char to `(vk, needs_shift)` on `hkl` if it maps to a
/// non-numpad, non-dead-key key without Ctrl/Alt modifiers.
fn layout_vk_for_char(ch: char, hkl: HKL) -> Option<(VIRTUAL_KEY, bool)> {
    if !ch.is_ascii() || ch.is_ascii_control() {
        return None;
    }
    let code = ch as u16;
    let scan = unsafe { VkKeyScanExW(code, hkl) };
    if scan == -1 {
        return None;
    }
    let [vk_byte, shift_state] = scan.to_le_bytes();
    if vk_byte == 0 || (0x60..=0x6F).contains(&vk_byte) {
        return None;
    }
    // Only handle unshifted (0) or Shift-only (1) to avoid AltGr/Ctrl+Alt dead-key ambiguities.
    if shift_state != 0 && shift_state != 1 {
        return None;
    }
    let mapped_char = unsafe { MapVirtualKeyExW(vk_byte as u32, MAPVK_VK_TO_CHAR, hkl) };
    // High bit indicates a dead key on international layouts; fall back to KEYEVENTF_UNICODE.
    if (mapped_char & 0x8000_0000) != 0 {
        return None;
    }
    Some((VIRTUAL_KEY(vk_byte as u16), shift_state == 1))
}

pub(crate) fn build_type_text_chunks(text: &str) -> Vec<(Vec<INPUT>, u64)> {
    build_type_text_chunks_with_hkl(text, active_foreground_hkl())
}

pub(crate) fn build_type_text_chunks_with_hkl(text: &str, hkl: HKL) -> Vec<(Vec<INPUT>, u64)> {
    let mut chunks = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut utf16_buf = [0u16; 2];

    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                chunks.push((
                    vec![key_input(VK_RETURN, false), key_input(VK_RETURN, true)],
                    6,
                ));
            }
            '\n' => {
                chunks.push((
                    vec![key_input(VK_RETURN, false), key_input(VK_RETURN, true)],
                    6,
                ));
            }
            '\t' => {
                chunks.push((
                    vec![key_input(VK_TAB, false), key_input(VK_TAB, true)],
                    6,
                ));
            }
            other => {
                if let Some((vk, needs_shift)) = layout_vk_for_char(other, hkl) {
                    if needs_shift {
                        chunks.push((vec![key_input(VK_LSHIFT, false)], 5));
                        chunks.push((vec![key_input(vk, false)], 3));
                        chunks.push((vec![key_input(vk, true)], 5));
                        chunks.push((vec![key_input(VK_LSHIFT, true)], 4));
                    } else {
                        chunks.push((vec![key_input(vk, false), key_input(vk, true)], 4));
                    }
                } else {
                    let mut char_inputs = Vec::with_capacity(4);
                    for &mut code_unit in other.encode_utf16(&mut utf16_buf) {
                        char_inputs.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VIRTUAL_KEY(0),
                                    wScan: code_unit,
                                    dwFlags: KEYEVENTF_UNICODE,
                                    time: 0,
                                    dwExtraInfo: WINDIVE_SYNTHETIC_EXTRA_INFO,
                                },
                            },
                        });
                        char_inputs.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VIRTUAL_KEY(0),
                                    wScan: code_unit,
                                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: WINDIVE_SYNTHETIC_EXTRA_INFO,
                                },
                            },
                        });
                    }
                    // Extra pacing for VK_PACKET so WinUI 3 / TSF drains before the next packet.
                    chunks.push((char_inputs, 12));
                }
            }
        }
    }

    chunks
}

fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        bail!(
            "SendInput only sent {sent} of {} events",
            inputs.len()
        );
    }
    Ok(())
}

pub(crate) fn map_key_to_vk(key: &str) -> Result<VIRTUAL_KEY> {
    if key == " " {
        return Ok(VK_SPACE);
    }
    let normalized = key.trim().to_ascii_lowercase();
    let vk = match normalized.as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "lctrl" | "lcontrol" | "leftctrl" | "leftcontrol" => VK_LCONTROL,
        "rctrl" | "rcontrol" | "rightctrl" | "rightcontrol" => VK_RCONTROL,
        "alt" | "menu" => VK_MENU,
        "lalt" | "lmenu" | "leftalt" => VK_LMENU,
        "ralt" | "rmenu" | "rightalt" | "altgr" => VK_RMENU,
        "shift" => VK_SHIFT,
        "lshift" | "leftshift" => VK_LSHIFT,
        "rshift" | "rightshift" => VK_RSHIFT,
        "win" | "windows" | "super" | "meta" | "lwin" | "leftwin" => VK_LWIN,
        "rwin" | "rightwin" => VK_RWIN,
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "tab" => VK_TAB,
        "space" | "spacebar" => VK_SPACE,
        "backspace" | "bksp" => VK_BACK,
        "del" | "delete" => VK_DELETE,
        "ins" | "insert" => VK_INSERT,
        "left" | "arrowleft" => VK_LEFT,
        "right" | "arrowright" => VK_RIGHT,
        "up" | "arrowup" => VK_UP,
        "down" | "arrowdown" => VK_DOWN,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "apps" | "contextmenu" | "menu_key" => VK_APPS,
        "capslock" | "caps" => VK_CAPITAL,
        "numlock" => VK_NUMLOCK,
        "scrolllock" | "scrlk" => VK_SCROLL,
        "printscreen" | "prtsc" | "prtscn" | "snapshot" => VK_SNAPSHOT,
        "pause" | "break" => VK_PAUSE,
        "numpad0" => VK_NUMPAD0,
        "numpad1" => VK_NUMPAD1,
        "numpad2" => VK_NUMPAD2,
        "numpad3" => VK_NUMPAD3,
        "numpad4" => VK_NUMPAD4,
        "numpad5" => VK_NUMPAD5,
        "numpad6" => VK_NUMPAD6,
        "numpad7" => VK_NUMPAD7,
        "numpad8" => VK_NUMPAD8,
        "numpad9" => VK_NUMPAD9,
        "multiply" | "numpad*" => VK_MULTIPLY,
        "add" | "numpad+" => VK_ADD,
        "subtract" | "numpad-" => VK_SUBTRACT,
        "decimal" | "numpad." => VK_DECIMAL,
        "divide" | "numpad/" => VK_DIVIDE,
        "+" | "plus" | "=" | "equal" | "equals" => VK_OEM_PLUS,
        "-" | "minus" => VK_OEM_MINUS,
        "," | "comma" => VK_OEM_COMMA,
        "." | "period" => VK_OEM_PERIOD,
        "/" | "slash" => VK_OEM_2,
        ";" | "semicolon" => VK_OEM_1,
        "'" | "quote" | "apostrophe" => VK_OEM_7,
        "[" | "lbracket" | "bracketleft" => VK_OEM_4,
        "]" | "rbracket" | "bracketright" => VK_OEM_6,
        "\\" | "backslash" => VK_OEM_5,
        "`" | "grave" | "tilde" | "backquote" => VK_OEM_3,
        "volumemute" | "mute" => VK_VOLUME_MUTE,
        "volumedown" => VK_VOLUME_DOWN,
        "volumeup" => VK_VOLUME_UP,
        "medianext" | "nexttrack" => VK_MEDIA_NEXT_TRACK,
        "mediaprev" | "prevtrack" => VK_MEDIA_PREV_TRACK,
        "mediastop" => VK_MEDIA_STOP,
        "mediaplaypause" | "playpause" => VK_MEDIA_PLAY_PAUSE,
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        "f13" => VK_F13,
        "f14" => VK_F14,
        "f15" => VK_F15,
        "f16" => VK_F16,
        "f17" => VK_F17,
        "f18" => VK_F18,
        "f19" => VK_F19,
        "f20" => VK_F20,
        "f21" => VK_F21,
        "f22" => VK_F22,
        "f23" => VK_F23,
        "f24" => VK_F24,
        "a" => VK_A,
        "b" => VK_B,
        "c" => VK_C,
        "d" => VK_D,
        "e" => VK_E,
        "f" => VK_F,
        "g" => VK_G,
        "h" => VK_H,
        "i" => VK_I,
        "j" => VK_J,
        "k" => VK_K,
        "l" => VK_L,
        "m" => VK_M,
        "n" => VK_N,
        "o" => VK_O,
        "p" => VK_P,
        "q" => VK_Q,
        "r" => VK_R,
        "s" => VK_S,
        "t" => VK_T,
        "u" => VK_U,
        "v" => VK_V,
        "w" => VK_W,
        "x" => VK_X,
        "y" => VK_Y,
        "z" => VK_Z,
        "0" => VK_0,
        "1" => VK_1,
        "2" => VK_2,
        "3" => VK_3,
        "4" => VK_4,
        "5" => VK_5,
        "6" => VK_6,
        "7" => VK_7,
        "8" => VK_8,
        "9" => VK_9,
        _ => {
            // VkKeyScanExW fallback for single-character layout keys.
            let mut chars = key.trim().chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let mut utf16 = [0u16; 2];
                let units = ch.encode_utf16(&mut utf16);
                if units.len() == 1 {
                    let scan = unsafe { VkKeyScanExW(units[0], GetKeyboardLayout(0)) };
                    if scan != -1 {
                        let [vk_byte, _shift] = scan.to_le_bytes();
                        if vk_byte != 0 {
                            return Ok(VIRTUAL_KEY(vk_byte as u16));
                        }
                    }
                }
            }
            bail!("Unknown key: {key}");
        }
    };
    Ok(vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_and_extended_keys() {
        assert_eq!(map_key_to_vk("ctrl").unwrap(), VK_CONTROL);
        assert_eq!(map_key_to_vk("lctrl").unwrap(), VK_LCONTROL);
        assert_eq!(map_key_to_vk("rctrl").unwrap(), VK_RCONTROL);
        assert_eq!(map_key_to_vk("ALT").unwrap(), VK_MENU);
        assert_eq!(map_key_to_vk("ralt").unwrap(), VK_RMENU);
        assert_eq!(map_key_to_vk("Shift").unwrap(), VK_SHIFT);
        assert_eq!(map_key_to_vk("lshift").unwrap(), VK_LSHIFT);
        assert_eq!(map_key_to_vk("win").unwrap(), VK_LWIN);
        assert_eq!(map_key_to_vk("rwin").unwrap(), VK_RWIN);
        assert_eq!(map_key_to_vk("enter").unwrap(), VK_RETURN);
        assert_eq!(map_key_to_vk("esc").unwrap(), VK_ESCAPE);
        assert_eq!(map_key_to_vk("tab").unwrap(), VK_TAB);
        assert_eq!(map_key_to_vk("insert").unwrap(), VK_INSERT);
        assert_eq!(map_key_to_vk("capslock").unwrap(), VK_CAPITAL);
        assert_eq!(map_key_to_vk("numpad5").unwrap(), VK_NUMPAD5);
        assert_eq!(map_key_to_vk("+").unwrap(), VK_OEM_PLUS);
        assert_eq!(map_key_to_vk("-").unwrap(), VK_OEM_MINUS);
        assert_eq!(map_key_to_vk(";").unwrap(), VK_OEM_1);
        assert_eq!(map_key_to_vk("c").unwrap(), VK_C);
        assert_eq!(map_key_to_vk("F4").unwrap(), VK_F4);
        assert_eq!(map_key_to_vk("f24").unwrap(), VK_F24);
        assert_eq!(map_key_to_vk("volumemute").unwrap(), VK_VOLUME_MUTE);
    }

    #[test]
    fn rejects_empty_shortcut_or_unknown_key() {
        assert!(InputController::send_shortcut(&[]).is_err());
        assert!(map_key_to_vk("nonexistent_key").is_err());
    }

    #[test]
    fn virtualdesk_normalization_handles_negative_multi_monitor_origins() {
        // Left secondary (-1920..0) + primary (0..1920) -> virt (-1920, 0, 3840, 1080)
        assert_eq!(
            to_virtualdesk_absolute(-1920, 0, -1920, 0, 3840, 1080),
            (0, 0)
        );
        assert_eq!(
            to_virtualdesk_absolute(1919, 1079, -1920, 0, 3840, 1080),
            (65535, 65535)
        );
        let (dx, dy) = to_virtualdesk_absolute(-960, 540, -1920, 0, 3840, 1080);
        assert!(dx > 16000 && dx < 17000);
        assert!(dy > 32000 && dy < 33500);
    }

    #[test]
    fn type_text_chunks_pace_per_char_with_extra_info_and_handle_multiline_and_emoji() {
        // Use lowercase 'h','i' so chunk count is layout-independent (5 or 8 chunks if shifted).
        let chunks = build_type_text_chunks("hi\r\n\t🚀");
        assert!(chunks.len() >= 5);
        let len = chunks.len();
        assert_eq!(chunks[len - 3].1, 6);
        assert_eq!(chunks[len - 2].1, 6);
        assert_eq!(chunks[len - 1].1, 12);
        assert_eq!(chunks[len - 1].0.len(), 4);

        for (chunk, _) in &chunks {
            for inp in chunk {
                assert_eq!(inp.r#type, INPUT_KEYBOARD);
                unsafe {
                    assert_eq!(inp.Anonymous.ki.dwExtraInfo, WINDIVE_SYNTHETIC_EXTRA_INFO);
                }
            }
        }
        unsafe {
            assert_eq!(chunks[len - 3].0[0].Anonymous.ki.wVk, VK_RETURN);
            assert!(chunks[len - 3].0[0].Anonymous.ki.wScan != 0);
            assert_eq!(chunks[len - 2].0[0].Anonymous.ki.wVk, VK_TAB);
            assert!(chunks[len - 2].0[0].Anonymous.ki.wScan != 0);
            assert!(chunks[len - 1].0[0]
                .Anonymous
                .ki
                .dwFlags
                .contains(KEYEVENTF_UNICODE));
        }

        // Verify uppercase character emits phased LSHIFT down -> key -> LSHIFT up on US layout.
        let shifted = build_type_text_chunks("A");
        assert!(
            shifted.len() == 4 || shifted.len() == 1,
            "expected phased shift (4 chunks) or unicode fallback (1 chunk), got {}",
            shifted.len()
        );
    }

    #[test]
    fn shortcut_phases_populate_scan_codes_extended_flags_and_reverse_ups() {
        let phases = build_shortcut_phases(&[VK_CONTROL, VK_SHIFT, VK_A]);
        assert_eq!(phases.modifier_downs.len(), 2);
        assert_eq!(phases.modifier_ups.len(), 2);
        unsafe {
            assert_eq!(phases.modifier_downs[0].Anonymous.ki.wVk, VK_CONTROL);
            assert!(phases.modifier_downs[0].Anonymous.ki.wScan != 0);
            assert_eq!(phases.modifier_downs[1].Anonymous.ki.wVk, VK_SHIFT);
            assert!(phases.modifier_downs[1].Anonymous.ki.wScan != 0);
            assert_eq!(phases.main_down.Anonymous.ki.wVk, VK_A);
            assert!(phases.main_down.Anonymous.ki.wScan != 0);
            assert!(!phases.main_down.Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
            assert!(phases.main_up.Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
            assert_eq!(phases.modifier_ups[0].Anonymous.ki.wVk, VK_SHIFT);
            assert!(phases.modifier_ups[0].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
            assert_eq!(phases.modifier_ups[1].Anonymous.ki.wVk, VK_CONTROL);
            assert!(phases.modifier_ups[1].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
        }

        let ext = key_input(VK_LEFT, false);
        unsafe {
            assert!(ext.Anonymous.ki.dwFlags.contains(KEYEVENTF_EXTENDEDKEY));
            assert_eq!(ext.Anonymous.ki.dwExtraInfo, WINDIVE_SYNTHETIC_EXTRA_INFO);
        }
    }

    #[test]
    fn held_inputs_state_releases_keys_and_mouse_in_reverse_order() {
        let mut state = HeldInputsState::default();
        state.push_key(VK_LSHIFT);
        state.push_key(VK_CONTROL);
        state.push_key(VK_LSHIFT); // duplicate ignored
        state.push_mouse_up(MOUSEEVENTF_LEFTUP);

        let release = state.drain_release_inputs();
        assert_eq!(release.len(), 3);
        unsafe {
            assert_eq!(release[0].r#type, INPUT_MOUSE);
            assert_eq!(release[0].Anonymous.mi.dwFlags, MOUSEEVENTF_LEFTUP);
            assert_eq!(
                release[0].Anonymous.mi.dwExtraInfo,
                WINDIVE_SYNTHETIC_EXTRA_INFO
            );

            assert_eq!(release[1].r#type, INPUT_KEYBOARD);
            assert_eq!(release[1].Anonymous.ki.wVk, VK_CONTROL);
            assert!(release[1].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));

            assert_eq!(release[2].r#type, INPUT_KEYBOARD);
            assert_eq!(release[2].Anonymous.ki.wVk, VK_LSHIFT);
            assert!(release[2].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
        }
        assert!(state.drain_release_inputs().is_empty());
    }

    #[test]
    fn minimum_jerk_satisfies_boundary_symmetry_and_monotonicity() {
        assert_eq!(minimum_jerk(-0.5), 0.0);
        assert_eq!(minimum_jerk(0.0), 0.0);
        assert!((minimum_jerk(0.5) - 0.5).abs() < 1e-12);
        assert_eq!(minimum_jerk(1.0), 1.0);
        assert_eq!(minimum_jerk(1.5), 1.0);
        assert_eq!(minimum_jerk(f64::NAN), 0.0);

        let mut prev = 0.0;
        for step in 1..=100 {
            let t = step as f64 / 100.0;
            let val = minimum_jerk(t);
            assert!(val >= prev, "minimum_jerk decreased at t={t}: {val} < {prev}");
            assert!((0.0..=1.0).contains(&val));
            prev = val;
        }
    }

    #[test]
    fn glide_geometry_duration_and_lean_stay_within_bounds() {
        assert_eq!(glide_duration_ms(0.0), 0.0);
        assert_eq!(glide_duration_ms(2.0), 0.0);
        let short = glide_duration_ms(20.0);
        let long = glide_duration_ms(2000.0);
        assert!((GLIDE_MIN_DURATION_MS..=GLIDE_MAX_DURATION_MS).contains(&short));
        assert!((GLIDE_MIN_DURATION_MS..=GLIDE_MAX_DURATION_MS).contains(&long));
        assert!(long >= short);

        let start: (f64, f64) = (100.0, 500.0);
        let target: (f64, f64) = (900.0, 500.0);
        let dist = (target.0 - start.0).hypot(target.1 - start.1);
        let ctrl = choose_arc_control_point(start, target, dist, Some((0, 0, 1920, 1080)));
        assert_eq!(evaluate_quadratic_arc(start, ctrl, target, 0.0), start);
        assert_eq!(evaluate_quadratic_arc(start, ctrl, target, 1.0), target);

        let mid = evaluate_quadratic_arc(start, ctrl, target, 0.5);
        assert!(mid.1 < 500.0 && mid.1 >= 500.0 - ARC_MAX_DEFLECTION_PX - 1e-6);

        let lean = compute_lean_rad((100.0, 500.0), (160.0, 510.0));
        assert!(lean.abs() <= 0.13);
    }
}
