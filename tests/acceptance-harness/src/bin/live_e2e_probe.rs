use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use image::GenericImageView;
use serde::Serialize;

use windive_core::{MemoryStore, WinDiveConfig};
use windive_windows::{
    clear_global_user_override, inspect_permissions, is_global_user_override_active,
    is_hook_running, set_global_ai_controlling, HeldInputGuard, InputController, MouseMonitor,
    ScreenCapture, UiAutomationReader, WindowContext,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CaptureSummary {
    ok: bool,
    screen_x: i32,
    screen_y: i32,
    width: i32,
    height: i32,
    image_width: i32,
    image_height: i32,
    png_bytes: usize,
    non_black_pixels_sampled: usize,
    error: Option<String>,
}

fn summarize_capture(res: Result<windive_windows::CapturedScreen>) -> CaptureSummary {
    match res {
        Ok(cap) => {
            let bytes = BASE64_STANDARD.decode(&cap.base64_png).unwrap_or_default();
            let mut non_black = 0usize;
            if let Ok(img) = image::load_from_memory(&bytes) {
                let (w, h) = img.dimensions();
                let step_x = (w / 32).max(1);
                let step_y = (h / 32).max(1);
                for y in (0..h).step_by(step_y as usize) {
                    for x in (0..w).step_by(step_x as usize) {
                        let px = img.get_pixel(x, y).0;
                        if px[0] > 0 || px[1] > 0 || px[2] > 0 {
                            non_black += 1;
                        }
                    }
                }
            }
            CaptureSummary {
                ok: !bytes.is_empty() && non_black > 0 && cap.width > 0 && cap.height > 0,
                screen_x: cap.screen_x,
                screen_y: cap.screen_y,
                width: cap.width,
                height: cap.height,
                image_width: cap.image_width,
                image_height: cap.image_height,
                png_bytes: bytes.len(),
                non_black_pixels_sampled: non_black,
                error: None,
            }
        }
        Err(err) => CaptureSummary {
            ok: false,
            screen_x: 0,
            screen_y: 0,
            width: 0,
            height: 0,
            image_width: 0,
            image_height: 0,
            png_bytes: 0,
            non_black_pixels_sampled: 0,
            error: Some(err.to_string()),
        },
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn run_screen_browser_uia(args: &[String]) -> Result<()> {
    if let Some(target) = arg_value(args, "--target") {
        let _ = WindowContext::focus_window(&target);
        std::thread::sleep(std::time::Duration::from_millis(350));
    }

    let fg = WindowContext::get_foreground_window();
    let hwnd = fg.as_ref().map(|f| f.hwnd).unwrap_or(0);
    let proc_name = fg.as_ref().map(|f| f.process_name.as_str());
    let win_title = fg.as_ref().map(|f| f.title.as_str());

    let virtual_capture = summarize_capture(ScreenCapture::capture_virtual_screen_base64());
    let window_capture = if hwnd != 0 {
        Some(summarize_capture(ScreenCapture::capture_window_base64(hwnd)))
    } else {
        None
    };

    let snapshot = if hwnd != 0 {
        UiAutomationReader::read_foreground_snapshot(hwnd, 80, proc_name, win_title)
    } else {
        Default::default()
    };

    let perms_unconsented = inspect_permissions(false, (hwnd != 0).then_some(hwnd));
    let perms_consented = inspect_permissions(true, (hwnd != 0).then_some(hwnd));

    let out = serde_json::json!({
        "foreground": fg,
        "virtualCapture": virtual_capture,
        "windowCapture": window_capture,
        "browserContext": snapshot.browser_context,
        "uiElementCount": snapshot.elements.len(),
        "elements": snapshot.elements,
        "uiTree": snapshot.ui_tree,
        "permissionsUnconsented": perms_unconsented,
        "permissionsConsented": perms_consented,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn run_mouse_keyboard_e2e(args: &[String]) -> Result<()> {
    if let Some(target) = arg_value(args, "--target") {
        WindowContext::focus_window(&target)
            .map_err(|e| anyhow::anyhow!("focus_window('{target}') failed: {e}"))?;
        std::thread::sleep(std::time::Duration::from_millis(350));
    }

    let x: i32 = arg_value(args, "--x")
        .context("--x required")?
        .parse()
        .context("invalid --x")?;
    let y: i32 = arg_value(args, "--y")
        .context("--y required")?
        .parse()
        .context("invalid --y")?;
    let text = arg_value(args, "--text").unwrap_or_else(|| "WinDive E2E OK".to_string());
    let skip_click = args.iter().any(|a| a == "--skip-click");

    let monitor = MouseMonitor::global();
    monitor.start()?;
    clear_global_user_override();
    set_global_ai_controlling(true);

    let _held_guard = HeldInputGuard;

    let mut glide_steps = 0usize;
    let glide_ok = InputController::glide_to(x, y, |_sx, _sy, _lean| {
        glide_steps += 1;
    })?;
    let override_after_glide = is_global_user_override_active();
    let hook_running = is_hook_running();
    let pos_after_glide = WindowContext::get_cursor_pos();

    let mut click_ok = true;
    if glide_ok && !skip_click {
        InputController::click(x, y, "left", false)?;
        std::thread::sleep(std::time::Duration::from_millis(120));
    } else if !glide_ok {
        click_ok = false;
    }

    // Type text and verify key_down/key_up cleanup
    InputController::type_text(&text)?;
    std::thread::sleep(std::time::Duration::from_millis(120));
    InputController::key_down("shift")?;
    InputController::release_all_held_inputs()?;

    // Select all & copy to clipboard so caller can verify real OS typing end-to-end
    InputController::press_key("a", &["ctrl".to_string()])?;
    std::thread::sleep(std::time::Duration::from_millis(60));
    InputController::press_key("c", &["ctrl".to_string()])?;
    std::thread::sleep(std::time::Duration::from_millis(80));

    set_global_ai_controlling(false);
    monitor.stop();

    let out = serde_json::json!({
        "hookRunning": hook_running,
        "glideOk": glide_ok,
        "glideSteps": glide_steps,
        "targetX": x,
        "targetY": y,
        "finalCursorX": pos_after_glide.0,
        "finalCursorY": pos_after_glide.1,
        "userOverrideTriggeredDuringSyntheticGlide": override_after_glide,
        "clickOk": click_ok,
        "typedText": text,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn run_verify_sqlite(args: &[String]) -> Result<()> {
    let db_path = PathBuf::from(arg_value(args, "--db").context("--db required")?);
    let store = MemoryStore::open_at(&db_path)?;
    let rows = store.recent_turns(200)?;
    let out = serde_json::json!({
        "rowCount": rows.len(),
        "newestId": rows.first().map(|r| &r.id),
        "oldestId": rows.last().map(|r| &r.id),
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn run_verify_config(args: &[String]) -> Result<()> {
    let dir = arg_value(args, "--dir").context("--dir required")?;
    std::env::set_var("WINDIVE_DATA_DIR", &dir);
    let cfg = WinDiveConfig::load_or_default()?;
    let rec = cfg.reconcile_legacy_defaults();
    let out = serde_json::json!({
        "activeProvider": rec.active_provider,
        "activeModel": rec.active_model,
        "sttMode": rec.stt_mode,
        "sttModel": rec.stt_model,
        "effectiveShareScreen": cfg.effective_share_screen(true),
        "blockedApps": cfg.safety_privacy.blocked_apps,
        "computerUseConsented": cfg.permissions.computer_use_consented,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mode = arg_value(&args, "--mode").unwrap_or_default();
    match mode.as_str() {
        "screen-browser-uia" => run_screen_browser_uia(&args),
        "mouse-keyboard-e2e" => run_mouse_keyboard_e2e(&args),
        "verify-sqlite" => run_verify_sqlite(&args),
        "verify-config" => run_verify_config(&args),
        other => bail!(
            "Unsupported --mode '{other}'. Expected screen-browser-uia | mouse-keyboard-e2e | verify-sqlite | verify-config"
        ),
    }
}
