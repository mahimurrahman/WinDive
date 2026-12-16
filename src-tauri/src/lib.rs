use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use hound::{SampleFormat as WavSampleFormat, WavSpec, WavWriter};
use serde::Serialize;
use serde_json::json;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Position, Size,
    State, WebviewUrl, WebviewWindowBuilder,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tokio::sync::Notify;
use uuid::Uuid;
use windive_core::{
    AcpAgentInfo, ActionOutcome, CoordinateMapper, DesktopAction, DoctorCheck, DoctorReport,
    LocalIntent, MemoryEntry, MemoryStore, MouseMonitorState, PendingAction, PermissionKind,
    PermissionReport, ProviderKind, ProviderStatus, RiskLevel, SafetyContext, SafetyPolicy,
    SafetyPrivacyConfig, ScreenAnnotation, ScreenContextPreview, SpeechVAD, SttMode, TurnRequest,
    TurnResponse, UiElementInfo, VadEvent, WinDiveConfig,
};
use windive_providers::{
    api_key_secret_name, auto_stt_candidates, detect_acp_agents, detect_installed_clis,
    summarize_ground_truth, test_cli_or_acp, transcribe_gemini_audio, transcribe_groq_whisper,
    transcribe_local_cli, transcribe_openai_whisper, DirectApiClient, ProviderRouter,
};
use windive_windows::{
    inspect_permissions, is_hook_running, open_settings_uri, probe_capture_capability,
    spawn_elevated_self, CapturedScreen, ForegroundWindowInfo, InstalledApps, InputController,
    MicRecorder, MouseMonitor, ScreenCapture, SecretStore, UiAutomationReader, WindowContext,
};

const HANDS_FREE_SAMPLE_RATE: u32 = 16_000;
const HANDS_FREE_CHUNK_SAMPLES: usize = 320; // 20 ms at 16 kHz
const HANDS_FREE_PREROLL_CHUNKS: usize = 10; // ~200 ms pre-roll
const MAX_AUTONOMOUS_STEPS: usize = 10;
const VERIFY_SCREEN_DELAY_MS: u64 = 420;
const FOCUS_SETTLE_DELAY_MS: u64 = 60;
const TRAY_ICON_ID: &str = "main-tray";
const TURNED_OFF_MSG: &str =
    "WinDive is turned off. Press Ctrl+Shift+P or click Power to turn it back on.";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateSnapshot {
    pub active_provider: ProviderKind,
    pub active_model: String,
    pub stt_mode: SttMode,
    pub stt_model: String,
    pub local_stt_path: String,
    pub custom_acp_cmd: String,
    pub is_recording: bool,
    pub is_hands_free: bool,
    pub is_running_turn: bool,
    #[serde(rename = "appEnabled")]
    pub app_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayOriginPayload {
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    scale_factor: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayTrailPoint {
    x: i32,
    y: i32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayTrailPayload {
    points: Vec<OverlayTrailPoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_combo: Option<Vec<String>>,
}

pub struct AppState {
    pub active_provider: Mutex<ProviderKind>,
    pub active_model: Mutex<String>,
    pub stt_mode: Mutex<SttMode>,
    pub stt_model: Mutex<String>,
    pub local_stt_path: Mutex<String>,
    pub custom_acp_cmd: Mutex<String>,
    pub share_screen: Mutex<bool>,
    pub speak_replies: Mutex<bool>,
    pub config: Mutex<WinDiveConfig>,
    pub memory: Arc<MemoryStore>,
    pub mic_recorder: Mutex<Option<MicRecorder>>,
    pub pending_actions: Mutex<HashMap<String, PendingAction>>,
    pub last_foreground_hwnd: Mutex<isize>,
    pub last_external_title: Mutex<Option<String>>,
    pub last_external_process: Mutex<Option<String>>,
    pub cached_models: Mutex<HashMap<ProviderKind, Vec<String>>>,
    pub hands_free_stop: Mutex<Option<Arc<AtomicBool>>>,
    pub is_hands_free: Mutex<bool>,
    pub cancel_turn: Arc<AtomicBool>,
    pub is_running_turn: Arc<AtomicBool>,
    pub cancel_notify: Arc<Notify>,
    pub app_enabled: Arc<AtomicBool>,
}

impl AppState {
    fn new() -> Self {
        let memory = MemoryStore::open_default()
            .or_else(|_| MemoryStore::open_in_memory())
            .expect("failed to initialize MemoryStore");

        let config = match WinDiveConfig::load_or_default() {
            Ok(cfg) => cfg,
            Err(err) => {
                tracing::warn!("Failed to load WinDiveConfig, falling back to default: {err}");
                WinDiveConfig::default()
            }
        };
        Self::from_parts(config, Arc::new(memory))
    }

    fn from_parts(config: WinDiveConfig, memory: Arc<MemoryStore>) -> Self {
        let reconciled = config.reconcile_legacy_defaults();

        Self {
            active_provider: Mutex::new(reconciled.active_provider),
            active_model: Mutex::new(reconciled.active_model),
            stt_mode: Mutex::new(reconciled.stt_mode),
            stt_model: Mutex::new(reconciled.stt_model),
            local_stt_path: Mutex::new(reconciled.local_stt_path),
            custom_acp_cmd: Mutex::new(reconciled.custom_acp_cmd),
            share_screen: Mutex::new(reconciled.share_screen),
            speak_replies: Mutex::new(reconciled.speak_replies),
            config: Mutex::new(config),
            memory,
            mic_recorder: Mutex::new(None),
            pending_actions: Mutex::new(HashMap::new()),
            last_foreground_hwnd: Mutex::new(0),
            last_external_title: Mutex::new(None),
            last_external_process: Mutex::new(None),
            cached_models: Mutex::new(HashMap::new()),
            hands_free_stop: Mutex::new(None),
            is_hands_free: Mutex::new(false),
            cancel_turn: Arc::new(AtomicBool::new(false)),
            is_running_turn: Arc::new(AtomicBool::new(false)),
            cancel_notify: Arc::new(Notify::new()),
            app_enabled: Arc::new(AtomicBool::new(true)),
        }
    }
}

#[tauri::command]
fn get_app_state(state: State<'_, Arc<AppState>>) -> Result<AppStateSnapshot, String> {
    Ok(AppStateSnapshot {
        active_provider: *state.active_provider.lock().unwrap(),
        active_model: state.active_model.lock().unwrap().clone(),
        stt_mode: *state.stt_mode.lock().unwrap(),
        stt_model: state.stt_model.lock().unwrap().clone(),
        local_stt_path: state.local_stt_path.lock().unwrap().clone(),
        custom_acp_cmd: state.custom_acp_cmd.lock().unwrap().clone(),
        is_recording: state.mic_recorder.lock().unwrap().is_some(),
        is_hands_free: *state.is_hands_free.lock().unwrap(),
        is_running_turn: state.is_running_turn.load(Ordering::SeqCst),
        app_enabled: state.app_enabled.load(Ordering::SeqCst),
    })
}

#[tauri::command]
fn get_app_config(state: State<'_, Arc<AppState>>) -> Result<WinDiveConfig, String> {
    Ok(state.config.lock().unwrap().clone())
}

#[tauri::command]
fn update_safety_settings(
    state: State<'_, Arc<AppState>>,
    safety: SafetyPrivacyConfig,
) -> Result<WinDiveConfig, String> {
    let mut cfg = state.config.lock().unwrap();
    cfg.safety_privacy = safety;
    cfg.save_default().map_err(|e| e.to_string())?;
    Ok(cfg.clone())
}

#[tauri::command]
fn list_provider_statuses(state: State<'_, Arc<AppState>>) -> Vec<ProviderStatus> {
    let detected = detect_installed_clis();
    let cached = state.cached_models.lock().unwrap();

    ProviderKind::all()
        .iter()
        .map(|&kind| {
            let free_models: Vec<String> = kind
                .free_models()
                .iter()
                .map(|m| (*m).to_string())
                .collect();
            let paid_models: Vec<String> = kind
                .paid_models()
                .iter()
                .map(|m| (*m).to_string())
                .collect();
            let available_models = cached.get(&kind).cloned().unwrap_or_else(|| {
                kind.recommended_models()
                    .iter()
                    .map(|m| (*m).to_string())
                    .collect()
            });

            if kind.is_direct_api() {
                let configured = SecretStore::has_secret(&api_key_secret_name(kind));
                ProviderStatus {
                    kind,
                    name: kind.display_name().to_string(),
                    configured,
                    is_direct_api: true,
                    default_model: kind.default_model().to_string(),
                    free_models,
                    paid_models,
                    available_models,
                    detail: if configured {
                        Some("API key stored in Windows Credential Manager".to_string())
                    } else {
                        None
                    },
                }
            } else {
                let matches: Vec<&(ProviderKind, bool, String)> =
                    detected.iter().filter(|(k, _, _)| *k == kind).collect();
                let configured = matches.iter().any(|(_, ok, _)| *ok);
                let detail = matches
                    .iter()
                    .map(|(_, _, d)| d.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ");

                ProviderStatus {
                    kind,
                    name: kind.display_name().to_string(),
                    configured,
                    is_direct_api: false,
                    default_model: kind.default_model().to_string(),
                    free_models,
                    paid_models,
                    available_models,
                    detail: if detail.is_empty() { None } else { Some(detail) },
                }
            }
        })
        .collect()
}

#[tauri::command]
async fn fetch_provider_models(
    kind: ProviderKind,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<String>, String> {
    if !kind.is_direct_api() {
        return Ok(kind
            .recommended_models()
            .iter()
            .map(|m| (*m).to_string())
            .collect());
    }

    let api_key = SecretStore::get_secret(&api_key_secret_name(kind))
        .map_err(|e| e.to_string())?
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| format!("{} API key is not configured.", kind.display_name()))?;

    let client = DirectApiClient::new().map_err(|e| e.to_string())?;
    let models = client
        .list_models(kind, api_key.trim())
        .await
        .map_err(|e| e.to_string())?;

    state
        .cached_models
        .lock()
        .unwrap()
        .insert(kind, models.clone());
    Ok(models)
}

#[tauri::command]
fn list_acp_agents() -> Vec<AcpAgentInfo> {
    detect_acp_agents()
}

#[tauri::command]
async fn test_cli_provider(
    kind: ProviderKind,
    custom_cmd: Option<String>,
) -> Result<String, String> {
    test_cli_or_acp(kind, custom_cmd.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn connect_api_provider(
    state: State<'_, Arc<AppState>>,
    kind: ProviderKind,
    api_key: String,
    model: String,
) -> Result<String, String> {
    if !kind.is_direct_api() {
        return Err(format!("{} does not use an API key", kind.display_name()));
    }
    let client = DirectApiClient::new().map_err(|e| e.to_string())?;
    let verify_msg = client
        .verify_key(kind, api_key.trim())
        .await
        .map_err(|e| e.to_string())?;

    SecretStore::set_secret(&api_key_secret_name(kind), api_key.trim())
        .map_err(|e| e.to_string())?;

    *state.active_provider.lock().unwrap() = kind;
    let chosen_model = if model.trim().is_empty() {
        kind.default_model().to_string()
    } else {
        model.trim().to_string()
    };
    *state.active_model.lock().unwrap() = chosen_model.clone();

    {
        let mut cfg = state.config.lock().unwrap();
        cfg.active_provider = Some(kind);
        cfg.active_model = Some(chosen_model);
        let _ = cfg.save_default();
    }

    Ok(verify_msg)
}

#[tauri::command]
fn remove_api_provider(state: State<'_, Arc<AppState>>, kind: ProviderKind) -> Result<(), String> {
    state.cached_models.lock().unwrap().remove(&kind);
    SecretStore::delete_secret(&api_key_secret_name(kind)).map_err(|e| e.to_string())
}

#[tauri::command]
fn select_provider(
    state: State<'_, Arc<AppState>>,
    kind: ProviderKind,
    model: String,
    custom_acp_cmd: Option<String>,
) -> Result<(), String> {
    *state.active_provider.lock().unwrap() = kind;
    let chosen_model = if model.trim().is_empty() {
        kind.default_model().to_string()
    } else {
        model.trim().to_string()
    };
    *state.active_model.lock().unwrap() = chosen_model.clone();

    let updated_acp = custom_acp_cmd.as_ref().map(|c| c.trim().to_string());
    if let Some(ref cmd) = updated_acp {
        *state.custom_acp_cmd.lock().unwrap() = cmd.clone();
    }

    {
        let mut cfg = state.config.lock().unwrap();
        cfg.active_provider = Some(kind);
        cfg.active_model = Some(chosen_model);
        if let Some(cmd) = updated_acp {
            cfg.custom_acp_cmd = Some(cmd);
        }
        let _ = cfg.save_default();
    }
    Ok(())
}

fn is_external_window(info: &ForegroundWindowInfo) -> bool {
    info.hwnd != 0 && !info.process_name.eq_ignore_ascii_case("windive.exe")
}

fn record_external_window(state: &AppState, info: &ForegroundWindowInfo) {
    if !is_external_window(info) {
        return;
    }
    *state.last_foreground_hwnd.lock().unwrap() = info.hwnd;
    *state.last_external_title.lock().unwrap() = Some(info.title.clone());
    *state.last_external_process.lock().unwrap() = Some(info.process_name.clone());
}

fn resolve_permission_target_hwnd(state: &AppState) -> Option<isize> {
    if let Some(info) = WindowContext::get_foreground_window() {
        if is_external_window(&info) {
            record_external_window(state, &info);
            return Some(info.hwnd);
        }
    }
    let last = *state.last_foreground_hwnd.lock().unwrap();
    if last != 0 {
        Some(last)
    } else {
        None
    }
}

fn has_capture_permission(report: &PermissionReport) -> bool {
    let session_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::InteractiveSession)
        .is_some_and(|i| i.granted);
    let capture_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::ScreenCapture)
        .is_some_and(|i| i.granted);
    session_ok && capture_ok
}

fn has_input_permission(report: &PermissionReport) -> bool {
    let session_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::InteractiveSession)
        .is_some_and(|i| i.granted);
    let consent_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::ComputerUseConsent)
        .is_some_and(|i| i.granted);
    session_ok && consent_ok && !report.target_requires_elevation
}

fn describe_missing_input_permission(report: &PermissionReport) -> String {
    let session_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::InteractiveSession)
        .is_some_and(|i| i.granted);
    if !session_ok {
        return "Interactive Windows desktop session is unavailable (locked, secure desktop, or Session 0).".to_string();
    }
    if report.target_requires_elevation {
        let target = report
            .target_window_label
            .as_deref()
            .unwrap_or("the foreground window");
        return format!(
            "Target window ({target}) runs with higher integrity (UIPI). Relaunch WinDive as Administrator (UAC) to send mouse/keyboard input to it."
        );
    }
    let consent_ok = report
        .items
        .iter()
        .find(|i| i.kind == PermissionKind::ComputerUseConsent)
        .is_some_and(|i| i.granted);
    if !consent_ok {
        return "Explicit Desktop Control Consent is required before WinDive can move the mouse or type on your desktop. Click \"Allow Desktop Control\" to grant consent.".to_string();
    }
    "Required Windows permissions are missing.".to_string()
}

fn blocked_turn_response(
    report: &PermissionReport,
    provider_used: String,
    model_used: String,
    message: &str,
) -> TurnResponse {
    TurnResponse {
        id: Uuid::new_v4().to_string(),
        message: message.to_string(),
        actions: Vec::new(),
        pending_confirmation: None,
        provider_used,
        model_used,
        local_only: true,
        ground_truth_summary: None,
        blocked_by_permission: Some(report.clone()),
    }
}

fn action_requires_computer_use_input(action: &DesktopAction) -> bool {
    matches!(
        action,
        DesktopAction::Move { .. }
            | DesktopAction::Click { .. }
            | DesktopAction::Drag { .. }
            | DesktopAction::TypeText { .. }
            | DesktopAction::Shortcut { .. }
            | DesktopAction::Scroll { .. }
            | DesktopAction::PressKey { .. }
            | DesktopAction::KeyDown { .. }
            | DesktopAction::KeyUp { .. }
            | DesktopAction::ClickElement { .. }
    )
}

#[tauri::command]
fn get_windows_permissions(state: State<'_, Arc<AppState>>) -> Result<PermissionReport, String> {
    let consented = state.config.lock().unwrap().permissions.computer_use_consented;
    let target_hwnd = resolve_permission_target_hwnd(&state);
    Ok(inspect_permissions(consented, target_hwnd))
}

#[tauri::command]
fn set_computer_use_consent(
    state: State<'_, Arc<AppState>>,
    consented: bool,
) -> Result<PermissionReport, String> {
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.permissions.computer_use_consented = consented;
        cfg.save_default().map_err(|e| e.to_string())?;
    }
    let target_hwnd = resolve_permission_target_hwnd(&state);
    Ok(inspect_permissions(consented, target_hwnd))
}

#[tauri::command]
fn request_windows_permission(
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
    kind: PermissionKind,
) -> Result<PermissionReport, String> {
    let consented = state.config.lock().unwrap().permissions.computer_use_consented;
    let target_hwnd = resolve_permission_target_hwnd(&state);

    match kind {
        PermissionKind::ScreenCapture | PermissionKind::Microphone => {
            let report = inspect_permissions(consented, target_hwnd);
            let uri = report
                .items
                .iter()
                .find(|i| i.kind == kind)
                .and_then(|i| i.settings_uri.as_deref())
                .unwrap_or(match kind {
                    PermissionKind::ScreenCapture => {
                        "ms-settings:privacy-graphicscaptureprogrammatic"
                    }
                    PermissionKind::Microphone => "ms-settings:privacy-microphone",
                    _ => "ms-settings:privacy",
                });
            open_settings_uri(uri).map_err(|e| e.to_string())?;
            Ok(inspect_permissions(consented, target_hwnd))
        }
        PermissionKind::ComputerUseConsent => {
            {
                let mut cfg = state.config.lock().unwrap();
                cfg.permissions.computer_use_consented = true;
                cfg.save_default().map_err(|e| e.to_string())?;
            }
            Ok(inspect_permissions(true, target_hwnd))
        }
        PermissionKind::UiAutomationAndUipi => {
            let prev_enabled = prepare_uac_relaunch_shutdown(&state, &app);
            match spawn_elevated_self() {
                Ok(()) => {
                    close_tray_and_windows(&app);
                    app.exit(0);
                    Ok(inspect_permissions(consented, target_hwnd))
                }
                Err(err) => {
                    restore_after_cancelled_uac(&state, &app, prev_enabled);
                    Err(err.to_string())
                }
            }
        }
        PermissionKind::InteractiveSession => Ok(inspect_permissions(consented, target_hwnd)),
    }
}

#[tauri::command]
fn get_mouse_monitor_state() -> Result<MouseMonitorState, String> {
    Ok(MouseMonitor::global().snapshot())
}

#[tauri::command]
fn resume_from_mouse_takeover(app: AppHandle) -> Result<(), String> {
    let monitor = MouseMonitor::global();
    monitor.clear_user_override();
    let snap = monitor.snapshot();
    emit_overlay_and_main(&app, "windive://mouse-state", &snap);
    Ok(())
}

#[tauri::command]
fn inspect_screen_context(state: State<'_, Arc<AppState>>) -> Result<ScreenContextPreview, String> {
    let (fg_hwnd, active_window_title, active_process) = resolve_target_window(&state);
    let (consented, safety_privacy) = {
        let cfg = state.config.lock().unwrap();
        (cfg.permissions.computer_use_consented, cfg.safety_privacy.clone())
    };

    let (screen_x, screen_y, screen_width, screen_height) = WindowContext::virtual_screen_bounds();
    let blocked = SafetyPolicy::is_blocked_app(active_process.as_deref(), &safety_privacy);
    let permissions = inspect_permissions(consented, (fg_hwnd != 0).then_some(fg_hwnd));

    if blocked {
        return Ok(ScreenContextPreview {
            active_window_title,
            active_process,
            screen_x,
            screen_y,
            screen_width,
            screen_height,
            browser_context: None,
            ui_element_count: 0,
            top_elements: Vec::new(),
            capture_available: false,
            permissions,
        });
    }

    let snapshot = UiAutomationReader::read_foreground_snapshot(
        fg_hwnd,
        40,
        active_process.as_deref(),
        active_window_title.as_deref(),
    );
    let ui_element_count = snapshot.elements.len();
    let top_elements: Vec<UiElementInfo> = snapshot.elements.into_iter().take(12).collect();
    let capture_available = has_capture_permission(&permissions);

    Ok(ScreenContextPreview {
        active_window_title,
        active_process,
        screen_x,
        screen_y,
        screen_width,
        screen_height,
        browser_context: snapshot.browser_context,
        ui_element_count,
        top_elements,
        capture_available,
        permissions,
    })
}

fn emit_overlay_and_main<S: Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    let _ = app.emit_to("overlay", event, payload.clone());
    let _ = app.emit_to("main", event, payload);
}

fn compute_overlay_origin(app: &AppHandle) -> OverlayOriginPayload {
    let (virt_x, virt_y, virt_w, virt_h) = WindowContext::virtual_screen_bounds();
    let scale_factor = app
        .get_webview_window("overlay")
        .and_then(|w| w.scale_factor().ok())
        .or_else(|| {
            app.primary_monitor()
                .ok()
                .flatten()
                .map(|m| m.scale_factor())
        })
        .unwrap_or(1.0);
    OverlayOriginPayload {
        origin_x: virt_x,
        origin_y: virt_y,
        width: virt_w.max(1),
        height: virt_h.max(1),
        scale_factor,
    }
}

fn sync_overlay_bounds_and_emit(app: &AppHandle) {
    let origin = compute_overlay_origin(app);
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_position(Position::Physical(PhysicalPosition::new(
            origin.origin_x,
            origin.origin_y,
        )));
        let _ = overlay.set_size(Size::Physical(PhysicalSize::new(
            origin.width as u32,
            origin.height as u32,
        )));
    }
    emit_overlay_and_main(app, "windive://overlay-origin", origin);
}

fn trigger_cancel_active_turn(state: &AppState, app: &AppHandle) {
    state.cancel_turn.store(true, Ordering::SeqCst);
    state.cancel_notify.notify_waiters();
    let _ = InputController::release_all_held_inputs();
    MouseMonitor::global().set_ai_controlling(false);
    let _ = app.emit_to("overlay", "windive://overlay-hide-cursor", ());
    emit_overlay_and_main(app, "windive://overlay-active", json!({ "active": false }));
    emit_overlay_and_main(app, "windive://mouse-state", MouseMonitor::global().snapshot());
}

#[tauri::command]
fn cancel_active_turn(state: State<'_, Arc<AppState>>, app: AppHandle) -> Result<(), String> {
    trigger_cancel_active_turn(&state, &app);
    Ok(())
}

fn stop_hands_free_state(state: &AppState, app: &AppHandle) {
    if let Some(flag) = state.hands_free_stop.lock().unwrap().take() {
        flag.store(true, Ordering::Relaxed);
    }
    *state.is_hands_free.lock().unwrap() = false;
    let _ = app.emit("windive://hands-free-stopped", ());
}

fn apply_app_enabled(state: &AppState, app: &AppHandle, enabled: bool) -> bool {
    state.app_enabled.store(enabled, Ordering::SeqCst);
    if !enabled {
        trigger_cancel_active_turn(state, app);
        stop_hands_free_state(state, app);
        let _ = state.mic_recorder.lock().unwrap().take();
        emit_overlay_and_main(app, "windive://app-enabled", json!({ "enabled": false }));
    } else {
        emit_overlay_and_main(app, "windive://app-enabled", json!({ "enabled": true }));
    }
    enabled
}

#[tauri::command]
fn set_app_enabled(
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
    enabled: bool,
) -> Result<bool, String> {
    Ok(apply_app_enabled(&state, &app, enabled))
}

fn toggle_main_window_visibility(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        if win.is_visible().unwrap_or(false) {
            let _ = win.hide();
        } else {
            show_main_window(app, true);
        }
    }
}

#[tauri::command]
fn toggle_island_visibility(app: AppHandle) {
    toggle_main_window_visibility(&app);
}

fn register_global_shortcuts(app: &AppHandle) {
    let gs = app.global_shortcut();
    let _ = gs.register(Shortcut::new(Some(Modifiers::CONTROL), Code::Space));
    let _ = gs.register(Shortcut::new(
        Some(Modifiers::CONTROL | Modifiers::SHIFT),
        Code::KeyJ,
    ));
    let _ = gs.register(Shortcut::new(
        Some(Modifiers::CONTROL | Modifiers::SHIFT),
        Code::KeyP,
    ));
    let _ = gs.register(Shortcut::new(
        Some(Modifiers::CONTROL | Modifiers::SHIFT),
        Code::KeyH,
    ));
    let _ = gs.register(Shortcut::new(
        Some(Modifiers::CONTROL | Modifiers::SHIFT),
        Code::KeyQ,
    ));
    let _ = gs.register(Shortcut::new(None, Code::Escape));
}

fn prepare_uac_relaunch_shutdown(state: &AppState, app: &AppHandle) -> bool {
    let prev_enabled = state.app_enabled.swap(false, Ordering::SeqCst);
    trigger_cancel_active_turn(state, app);
    stop_hands_free_state(state, app);
    let _ = state.mic_recorder.lock().unwrap().take();
    let _ = InputController::release_all_held_inputs();
    MouseMonitor::global().set_ai_controlling(false);
    MouseMonitor::global().stop();
    let _ = app.global_shortcut().unregister_all();
    prev_enabled
}

fn close_tray_and_windows(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ICON_ID);
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.close();
    }
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.close();
    }
}

fn restore_after_cancelled_uac(state: &AppState, app: &AppHandle, prev_enabled: bool) {
    state.app_enabled.store(prev_enabled, Ordering::SeqCst);
    emit_overlay_and_main(
        app,
        "windive://app-enabled",
        json!({ "enabled": prev_enabled }),
    );
    if let Err(err) = MouseMonitor::global().start() {
        tracing::warn!("Failed to restart MouseMonitor after cancelled UAC: {err}");
    }
    emit_overlay_and_main(app, "windive://mouse-state", MouseMonitor::global().snapshot());
    register_global_shortcuts(app);
}

fn perform_orderly_shutdown(state: &AppState, app: &AppHandle) {
    let _ = prepare_uac_relaunch_shutdown(state, app);
    close_tray_and_windows(app);
}

fn perform_quit(state: &AppState, app: &AppHandle) {
    perform_orderly_shutdown(state, app);
    app.exit(0);
}

#[tauri::command]
fn quit_app(state: State<'_, Arc<AppState>>, app: AppHandle) {
    perform_quit(&state, &app);
}

async fn wait_for_cancel(cancel_flag: &AtomicBool, notify: &Notify) {
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if cancel_flag.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

async fn wait_for_takeover() {
    let notify = MouseMonitor::global().subscribe();
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if MouseMonitor::global().is_user_override_active() {
            return;
        }
        notified.await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SleepOutcome {
    Elapsed,
    Cancelled,
    Takeover,
}

async fn sleep_or_cancel_or_takeover(
    ms: u64,
    cancel_flag: &AtomicBool,
    notify: &Notify,
) -> SleepOutcome {
    if cancel_flag.load(Ordering::SeqCst) {
        return SleepOutcome::Cancelled;
    }
    if MouseMonitor::global().is_user_override_active() {
        return SleepOutcome::Takeover;
    }
    if ms == 0 {
        return SleepOutcome::Elapsed;
    }
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(ms)) => {
            if cancel_flag.load(Ordering::SeqCst) {
                SleepOutcome::Cancelled
            } else if MouseMonitor::global().is_user_override_active() {
                SleepOutcome::Takeover
            } else {
                SleepOutcome::Elapsed
            }
        }
        _ = wait_for_cancel(cancel_flag, notify) => SleepOutcome::Cancelled,
        _ = wait_for_takeover() => SleepOutcome::Takeover,
    }
}

fn resolve_target_window(state: &AppState) -> (isize, Option<String>, Option<String>) {
    let fg = WindowContext::get_foreground_window();
    match fg {
        Some(ref info) if is_external_window(info) => {
            record_external_window(state, info);
            (
                info.hwnd,
                Some(info.title.clone()),
                Some(info.process_name.clone()),
            )
        }
        _ => (
            *state.last_foreground_hwnd.lock().unwrap(),
            state.last_external_title.lock().unwrap().clone(),
            state.last_external_process.lock().unwrap().clone(),
        ),
    }
}

fn refresh_external_hwnd(fallback_hwnd: isize) -> isize {
    if let Some(info) = WindowContext::get_foreground_window() {
        if is_external_window(&info) {
            return info.hwnd;
        }
    }
    fallback_hwnd
}

async fn restore_focus_for_input(foreground_hwnd: isize) {
    if foreground_hwnd != 0 {
        WindowContext::restore_foreground_window(foreground_hwnd);
        tokio::time::sleep(Duration::from_millis(FOCUS_SETTLE_DELAY_MS)).await;
    }
}

fn scale_dimension(val: i32, img_dim: i32, scr_dim: i32) -> i32 {
    if img_dim > 0 && scr_dim > 0 {
        ((val as f64) * (scr_dim as f64) / (img_dim as f64))
            .round()
            .max(1.0) as i32
    } else {
        val
    }
}

fn map_annotation_to_screen(
    ann: &ScreenAnnotation,
    img_w: i32,
    img_h: i32,
    scr_x: i32,
    scr_y: i32,
    scr_w: i32,
    scr_h: i32,
) -> ScreenAnnotation {
    let (sx, sy) = CoordinateMapper::image_to_screen_with_origin(
        ann.x, ann.y, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
    );
    let mapped_to = match (ann.to_x, ann.to_y) {
        (Some(tx), Some(ty)) => {
            let (stx, sty) = CoordinateMapper::image_to_screen_with_origin(
                tx, ty, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
            );
            (Some(stx), Some(sty))
        }
        _ => (ann.to_x, ann.to_y),
    };
    ScreenAnnotation {
        kind: ann.kind.clone(),
        x: sx,
        y: sy,
        width: ann.width.map(|w| scale_dimension(w, img_w, scr_w)),
        height: ann.height.map(|h| scale_dimension(h, img_h, scr_h)),
        to_x: mapped_to.0,
        to_y: mapped_to.1,
        label: ann.label.clone(),
        color_hex: ann.color_hex.clone(),
    }
}

fn map_action_to_screen(
    action: &DesktopAction,
    img_w: i32,
    img_h: i32,
    scr_x: i32,
    scr_y: i32,
    scr_w: i32,
    scr_h: i32,
) -> DesktopAction {
    match action {
        DesktopAction::Move { x, y } => {
            let (sx, sy) = CoordinateMapper::image_to_screen_with_origin(
                *x, *y, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
            );
            DesktopAction::Move { x: sx, y: sy }
        }
        DesktopAction::Click {
            x,
            y,
            button,
            double_click,
        } => {
            let (sx, sy) = CoordinateMapper::image_to_screen_with_origin(
                *x, *y, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
            );
            DesktopAction::Click {
                x: sx,
                y: sy,
                button: button.clone(),
                double_click: *double_click,
            }
        }
        DesktopAction::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => {
            let (sfx, sfy) = CoordinateMapper::image_to_screen_with_origin(
                *from_x, *from_y, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
            );
            let (stx, sty) = CoordinateMapper::image_to_screen_with_origin(
                *to_x, *to_y, img_w, img_h, scr_x, scr_y, scr_w, scr_h,
            );
            DesktopAction::Drag {
                from_x: sfx,
                from_y: sfy,
                to_x: stx,
                to_y: sty,
            }
        }
        DesktopAction::Annotate {
            kind,
            x,
            y,
            width,
            height,
            to_x,
            to_y,
            label,
            color_hex,
        } => {
            let mapped = map_annotation_to_screen(
                &ScreenAnnotation {
                    kind: kind.clone(),
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                    to_x: *to_x,
                    to_y: *to_y,
                    label: label.clone(),
                    color_hex: color_hex.clone(),
                },
                img_w,
                img_h,
                scr_x,
                scr_y,
                scr_w,
                scr_h,
            );
            DesktopAction::Annotate {
                kind: mapped.kind,
                x: mapped.x,
                y: mapped.y,
                width: mapped.width,
                height: mapped.height,
                to_x: mapped.to_x,
                to_y: mapped.to_y,
                label: mapped.label,
                color_hex: mapped.color_hex,
            }
        }
        other => other.clone(),
    }
}

fn resolve_annotation_for_screen(
    ann: &ScreenAnnotation,
    captured: Option<&CapturedScreen>,
) -> ScreenAnnotation {
    match captured {
        Some(cap) => {
            let img_w = if cap.image_width > 0 {
                cap.image_width
            } else {
                cap.width
            };
            let img_h = if cap.image_height > 0 {
                cap.image_height
            } else {
                cap.height
            };
            map_annotation_to_screen(
                ann,
                img_w,
                img_h,
                cap.screen_x,
                cap.screen_y,
                cap.width,
                cap.height,
            )
        }
        None => ann.clone(),
    }
}

fn resolve_action_for_screen(
    action: &DesktopAction,
    captured: Option<&CapturedScreen>,
) -> DesktopAction {
    match captured {
        Some(cap) => {
            let img_w = if cap.image_width > 0 {
                cap.image_width
            } else {
                cap.width
            };
            let img_h = if cap.image_height > 0 {
                cap.image_height
            } else {
                cap.height
            };
            map_action_to_screen(
                action,
                img_w,
                img_h,
                cap.screen_x,
                cap.screen_y,
                cap.width,
                cap.height,
            )
        }
        None => action.clone(),
    }
}

fn format_action_label(action: &DesktopAction) -> String {
    match action {
        DesktopAction::Respond { .. } => "Respond".to_string(),
        DesktopAction::Move { x, y } => format!("Move ({x}, {y})"),
        DesktopAction::Click {
            x,
            y,
            button,
            double_click,
        } => {
            let btn = button.as_deref().unwrap_or("left");
            if double_click.unwrap_or(false) {
                format!("Double-click {btn} ({x}, {y})")
            } else if btn.eq_ignore_ascii_case("left") {
                format!("Click ({x}, {y})")
            } else {
                format!("Click {btn} ({x}, {y})")
            }
        }
        DesktopAction::ClickElement {
            element_index,
            button,
            double_click,
        } => {
            let btn = button.as_deref().unwrap_or("left");
            if double_click.unwrap_or(false) {
                format!("Double-click element #{element_index}")
            } else if btn.eq_ignore_ascii_case("left") {
                format!("ClickElement #{element_index}")
            } else {
                format!("ClickElement {btn} #{element_index}")
            }
        }
        DesktopAction::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => format!("Drag ({from_x}, {from_y}) -> ({to_x}, {to_y})"),
        DesktopAction::TypeText { text } => format!("TypeText ({} chars)", text.chars().count()),
        DesktopAction::Shortcut { keys } => format!("Shortcut {}", keys.join("+")),
        DesktopAction::PressKey { key, modifiers } => {
            if let Some(mods) = modifiers.as_ref().filter(|m| !m.is_empty()) {
                format!("PressKey {}+{key}", mods.join("+"))
            } else {
                format!("PressKey {key}")
            }
        }
        DesktopAction::KeyDown { key } => format!("KeyDown {key}"),
        DesktopAction::KeyUp { key } => format!("KeyUp {key}"),
        DesktopAction::FocusWindow { title_or_process } => {
            format!("FocusWindow {title_or_process}")
        }
        DesktopAction::Scroll { delta } => format!("Scroll {delta}"),
        DesktopAction::OpenApp { name } => format!("OpenApp {name}"),
        DesktopAction::OpenUrl { url } => format!("OpenUrl {url}"),
        DesktopAction::Wait { duration_ms } => format!("Wait {duration_ms}ms"),
        DesktopAction::Annotate { kind, x, y, .. } => format!("Annotate {kind} ({x}, {y})"),
        DesktopAction::ClearAnnotations => "ClearAnnotations".to_string(),
    }
}

fn emit_glide_step(
    app: &AppHandle,
    trail: &mut Vec<OverlayTrailPoint>,
    last_emit: &mut Instant,
    gx: i32,
    gy: i32,
    lean: f64,
    label: &str,
    clicking: bool,
    button: Option<&str>,
) {
    let _ = app.emit_to(
        "overlay",
        "windive://overlay-cursor",
        json!({
            "x": gx,
            "y": gy,
            "lean": lean,
            "label": label,
            "clicking": clicking,
            "button": button,
        }),
    );

    if trail
        .last()
        .is_none_or(|pt| (pt.x - gx).abs() > 2 || (pt.y - gy).abs() > 2)
    {
        if trail.len() >= 10 {
            trail.remove(0);
        }
        trail.push(OverlayTrailPoint { x: gx, y: gy });
    }

    if last_emit.elapsed() >= Duration::from_millis(24) {
        let _ = app.emit_to(
            "overlay",
            "windive://overlay-trail",
            OverlayTrailPayload {
                points: trail.clone(),
                key_combo: None,
            },
        );
        *last_emit = Instant::now();
    }
}

struct ActionExecResult {
    user_note: Option<String>,
    outcome_detail: String,
    user_took_over: bool,
    counts_as_action: bool,
}

struct RunningTurnGuard {
    app: AppHandle,
    state: Arc<AppState>,
}

impl Drop for RunningTurnGuard {
    fn drop(&mut self) {
        let _ = InputController::release_all_held_inputs();
        MouseMonitor::global().set_ai_controlling(false);
        self.state.is_running_turn.store(false, Ordering::SeqCst);
        emit_overlay_and_main(
            &self.app,
            "windive://overlay-active",
            json!({ "active": false }),
        );
        emit_overlay_and_main(
            &self.app,
            "windive://mouse-state",
            MouseMonitor::global().snapshot(),
        );
    }
}

async fn execute_mapped_action(
    app: &AppHandle,
    state: &Arc<AppState>,
    action: &DesktopAction,
    foreground_hwnd: isize,
    ui_elements: &[UiElementInfo],
) -> Result<ActionExecResult, String> {
    let cancel_flag = Arc::clone(&state.cancel_turn);
    let notify = Arc::clone(&state.cancel_notify);

    match action {
        DesktopAction::Respond { text } => Ok(ActionExecResult {
            user_note: None,
            outcome_detail: text.trim().to_string(),
            user_took_over: false,
            counts_as_action: false,
        }),
        DesktopAction::Move { x, y } => {
            let (tx, ty) = (*x, *y);
            let app_cb = app.clone();
            let cancel_cb = Arc::clone(&cancel_flag);
            let cancel_for_glide = Arc::clone(&cancel_flag);
            let mut trail = Vec::with_capacity(10);
            let mut last_emit = Instant::now() - Duration::from_millis(30);
            let arrived = tokio::task::spawn_blocking(move || {
                InputController::glide_to_cancellable(tx, ty, Some(cancel_for_glide.as_ref()), move |gx, gy, lean| {
                    if !cancel_cb.load(Ordering::SeqCst) {
                        emit_glide_step(
                            &app_cb,
                            &mut trail,
                            &mut last_emit,
                            gx,
                            gy,
                            lean,
                            "Moving...",
                            false,
                            None,
                        );
                    }
                })
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            let took_over = !arrived && MouseMonitor::global().is_user_override_active();
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: if arrived {
                    "OK".to_string()
                } else {
                    "Interrupted".to_string()
                },
                user_took_over: took_over,
                counts_as_action: true,
            })
        }
        DesktopAction::Click {
            x,
            y,
            button,
            double_click,
        } => {
            restore_focus_for_input(foreground_hwnd).await;
            let (tx, ty) = (*x, *y);
            let btn = button.as_deref().unwrap_or("left").to_string();
            let dbl = double_click.unwrap_or(false);
            let click_label = if dbl {
                "Double-clicking..."
            } else if btn.eq_ignore_ascii_case("right") {
                "Right-clicking..."
            } else {
                "Clicking..."
            };

            let app_cb = app.clone();
            let cancel_cb = Arc::clone(&cancel_flag);
            let cancel_for_glide = Arc::clone(&cancel_flag);
            let label_for_cb = click_label.to_string();
            let btn_cb = btn.clone();
            let btn_for_click = btn.clone();
            let mut trail = Vec::with_capacity(10);
            let mut last_emit = Instant::now() - Duration::from_millis(30);
            let arrived = tokio::task::spawn_blocking(move || {
                InputController::click_with_glide_cancellable(
                    tx,
                    ty,
                    &btn_for_click,
                    dbl,
                    Some(cancel_for_glide.as_ref()),
                    move |gx, gy, lean| {
                        if !cancel_cb.load(Ordering::SeqCst) {
                            emit_glide_step(
                                &app_cb,
                                &mut trail,
                                &mut last_emit,
                                gx,
                                gy,
                                lean,
                                &label_for_cb,
                                false,
                                Some(&btn_cb),
                            );
                        }
                    },
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            if arrived && !cancel_flag.load(Ordering::SeqCst) {
                let _ = app.emit_to(
                    "overlay",
                    "windive://overlay-cursor",
                    json!({
                        "x": tx,
                        "y": ty,
                        "lean": 0.0,
                        "label": click_label,
                        "clicking": true,
                        "button": btn,
                    }),
                );
                let _ = app.emit_to(
                    "overlay",
                    "windive://overlay-ripple",
                    json!({ "x": tx, "y": ty, "button": btn, "doubleClick": dbl }),
                );
                tokio::time::sleep(Duration::from_millis(80)).await;
                let _ = app.emit_to(
                    "overlay",
                    "windive://overlay-cursor",
                    json!({
                        "x": tx,
                        "y": ty,
                        "lean": 0.0,
                        "label": click_label,
                        "clicking": false,
                        "button": btn,
                    }),
                );
            }

            let took_over = !arrived && MouseMonitor::global().is_user_override_active();
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: if arrived {
                    "OK".to_string()
                } else {
                    "Interrupted".to_string()
                },
                user_took_over: took_over,
                counts_as_action: true,
            })
        }
        DesktopAction::ClickElement {
            element_index,
            button,
            double_click,
        } => {
            let el = ui_elements
                .iter()
                .find(|e| e.index == *element_index)
                .or_else(|| ui_elements.get(*element_index))
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "UI element #{element_index} was not found in the current foreground snapshot"
                    )
                })?;

            restore_focus_for_input(foreground_hwnd).await;
            let (tx, ty) = (el.cx, el.cy);
            let btn = button.as_deref().unwrap_or("left").to_string();
            let dbl = double_click.unwrap_or(false);
            let click_label = if el.name.trim().is_empty() || el.is_password {
                format!("Clicking element #{element_index}...")
            } else {
                format!("Clicking \"{}\"...", el.name.trim())
            };

            let app_cb = app.clone();
            let cancel_cb = Arc::clone(&cancel_flag);
            let cancel_for_glide = Arc::clone(&cancel_flag);
            let label_for_cb = click_label.clone();
            let btn_cb = btn.clone();
            let mut trail = Vec::with_capacity(10);
            let mut last_emit = Instant::now() - Duration::from_millis(30);
            let arrived = tokio::task::spawn_blocking(move || {
                InputController::glide_to_cancellable(
                    tx,
                    ty,
                    Some(cancel_for_glide.as_ref()),
                    move |gx, gy, lean| {
                        if !cancel_cb.load(Ordering::SeqCst) {
                            emit_glide_step(
                                &app_cb,
                                &mut trail,
                                &mut last_emit,
                                gx,
                                gy,
                                lean,
                                &label_for_cb,
                                false,
                                Some(&btn_cb),
                            );
                        }
                    },
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            if !arrived {
                let took_over = MouseMonitor::global().is_user_override_active();
                return Ok(ActionExecResult {
                    user_note: None,
                    outcome_detail: "Interrupted".to_string(),
                    user_took_over: took_over,
                    counts_as_action: true,
                });
            }

            let btn_for_uia = btn.clone();
            let detail = tokio::task::spawn_blocking(move || {
                UiAutomationReader::click_ui_element(foreground_hwnd, &el, &btn_for_uia, dbl)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            let _ = app.emit_to(
                "overlay",
                "windive://overlay-cursor",
                json!({
                    "x": tx,
                    "y": ty,
                    "lean": 0.0,
                    "label": click_label,
                    "clicking": true,
                    "button": btn,
                }),
            );
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-ripple",
                json!({ "x": tx, "y": ty, "button": btn, "doubleClick": dbl }),
            );
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-cursor",
                json!({
                    "x": tx,
                    "y": ty,
                    "lean": 0.0,
                    "label": click_label,
                    "clicking": false,
                    "button": btn,
                }),
            );

            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: detail,
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => {
            restore_focus_for_input(foreground_hwnd).await;
            let (fx, fy, tx, ty) = (*from_x, *from_y, *to_x, *to_y);
            let app_cb = app.clone();
            let cancel_cb = Arc::clone(&cancel_flag);
            let cancel_for_glide = Arc::clone(&cancel_flag);
            let mut trail = Vec::with_capacity(10);
            let mut last_emit = Instant::now() - Duration::from_millis(30);
            let arrived = tokio::task::spawn_blocking(move || {
                InputController::drag_with_glide_cancellable(
                    fx,
                    fy,
                    tx,
                    ty,
                    Some(cancel_for_glide.as_ref()),
                    move |gx, gy, lean| {
                        if !cancel_cb.load(Ordering::SeqCst) {
                            emit_glide_step(
                                &app_cb,
                                &mut trail,
                                &mut last_emit,
                                gx,
                                gy,
                                lean,
                                "Dragging...",
                                true,
                                Some("left"),
                            );
                        }
                    },
                )
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;

            if arrived && !cancel_flag.load(Ordering::SeqCst) {
                let _ = app.emit_to(
                    "overlay",
                    "windive://overlay-ripple",
                    json!({ "x": tx, "y": ty, "button": "left", "doubleClick": false }),
                );
                let _ = app.emit_to(
                    "overlay",
                    "windive://overlay-cursor",
                    json!({
                        "x": tx,
                        "y": ty,
                        "lean": 0.0,
                        "label": "Dragging...",
                        "clicking": false,
                        "button": "left",
                    }),
                );
            }

            let took_over = !arrived && MouseMonitor::global().is_user_override_active();
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: if arrived {
                    "OK".to_string()
                } else {
                    "Interrupted".to_string()
                },
                user_took_over: took_over,
                counts_as_action: true,
            })
        }
        DesktopAction::TypeText { text } => {
            let (cx, cy) = WindowContext::get_cursor_pos();
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-cursor",
                json!({
                    "x": cx,
                    "y": cy,
                    "lean": 0.0,
                    "label": "Typing...",
                    "clicking": false
                }),
            );
            restore_focus_for_input(foreground_hwnd).await;
            let text_owned = text.clone();
            tokio::task::spawn_blocking(move || InputController::type_text(&text_owned))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::Shortcut { keys } => {
            emit_overlay_and_main(
                app,
                "windive://overlay-trail",
                OverlayTrailPayload {
                    points: Vec::new(),
                    key_combo: Some(keys.clone()),
                },
            );
            restore_focus_for_input(foreground_hwnd).await;
            let keys_owned = keys.clone();
            tokio::task::spawn_blocking(move || InputController::send_shortcut(&keys_owned))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::PressKey { key, modifiers } => {
            let mods = modifiers.clone().unwrap_or_default();
            let mut combo = mods.clone();
            combo.push(key.clone());
            emit_overlay_and_main(
                app,
                "windive://overlay-trail",
                OverlayTrailPayload {
                    points: Vec::new(),
                    key_combo: Some(combo),
                },
            );
            restore_focus_for_input(foreground_hwnd).await;
            let key_owned = key.clone();
            tokio::task::spawn_blocking(move || InputController::press_key(&key_owned, &mods))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::KeyDown { key } => {
            emit_overlay_and_main(
                app,
                "windive://overlay-trail",
                OverlayTrailPayload {
                    points: Vec::new(),
                    key_combo: Some(vec![format!("Hold {key}")]),
                },
            );
            restore_focus_for_input(foreground_hwnd).await;
            let key_owned = key.clone();
            tokio::task::spawn_blocking(move || InputController::key_down(&key_owned))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: format!("Held key {key}"),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::KeyUp { key } => {
            let key_owned = key.clone();
            tokio::task::spawn_blocking(move || InputController::key_up(&key_owned))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: format!("Released key {key}"),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::FocusWindow { title_or_process } => {
            let needle = title_or_process.clone();
            let focused = tokio::task::spawn_blocking(move || WindowContext::focus_window(&needle))
                .await
                .map_err(|e| e.to_string())??;
            if let Some(info) = WindowContext::get_foreground_window() {
                record_external_window(state, &info);
            }
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: format!("Focused {focused}"),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::Scroll { delta } => {
            restore_focus_for_input(foreground_hwnd).await;
            let d = *delta;
            tokio::task::spawn_blocking(move || InputController::scroll(d))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::OpenApp { name } => {
            let launched = InstalledApps::launch_app(name).map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: Some(launched.clone()),
                outcome_detail: launched,
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::OpenUrl { url } => {
            InstalledApps::open_url(url).map_err(|e| e.to_string())?;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::Wait { duration_ms } => {
            let clamped = (*duration_ms).min(10_000);
            let outcome = sleep_or_cancel_or_takeover(clamped, &cancel_flag, &notify).await;
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: outcome == SleepOutcome::Takeover,
                counts_as_action: true,
            })
        }
        DesktopAction::Annotate {
            kind,
            x,
            y,
            width,
            height,
            to_x,
            to_y,
            label,
            color_hex,
        } => {
            let ann = ScreenAnnotation {
                kind: kind.clone(),
                x: *x,
                y: *y,
                width: *width,
                height: *height,
                to_x: *to_x,
                to_y: *to_y,
                label: label.clone(),
                color_hex: color_hex.clone(),
            };
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-annotations",
                json!({ "annotations": [ann] }),
            );
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
        DesktopAction::ClearAnnotations => {
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-annotations",
                json!({ "annotations": Vec::<ScreenAnnotation>::new(), "clear": true }),
            );
            Ok(ActionExecResult {
                user_note: None,
                outcome_detail: "OK".to_string(),
                user_took_over: false,
                counts_as_action: true,
            })
        }
    }
}

fn append_respond_text(final_message: &mut String, actions: &[DesktopAction]) {
    for action in actions {
        if let DesktopAction::Respond { text } = action {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if final_message.is_empty() {
                *final_message = trimmed.to_string();
            } else if !final_message.contains(trimmed) {
                final_message.push_str("\n\n");
                final_message.push_str(trimmed);
            }
        }
    }
}

fn finalize_turn_message(
    mut final_message: String,
    extra_notes: &[String],
    previous_outcomes: &[ActionOutcome],
    user_took_over: bool,
    cancelled: bool,
) -> String {
    if !extra_notes.is_empty() {
        if !final_message.is_empty() {
            final_message.push_str("\n\n");
        }
        final_message.push_str(&extra_notes.join("\n"));
    }

    if user_took_over {
        if !final_message.is_empty() {
            final_message.push_str("\n\n");
        }
        final_message.push_str("Stopped because you moved the mouse.");
    } else if cancelled && final_message.is_empty() {
        final_message = "Stopped by user.".to_string();
    } else if final_message.is_empty() {
        if let Some(last) = previous_outcomes
            .iter()
            .rev()
            .find(|o| o.action_label != "Respond")
        {
            final_message = format!("Completed: {}", last.action_label);
        }
    }

    final_message
}

enum StepRaceAbort {
    Cancelled,
    Takeover,
}

async fn execute_turn_internal(
    app: &AppHandle,
    state: &Arc<AppState>,
    prompt: String,
    share_screen: bool,
) -> Result<TurnResponse, String> {
    if !state.app_enabled.load(Ordering::SeqCst) {
        return Err(TURNED_OFF_MSG.to_string());
    }
    if state.is_running_turn.swap(true, Ordering::SeqCst) {
        return Err("An autonomous turn is already running. Press Esc to stop it first.".to_string());
    }
    state.cancel_turn.store(false, Ordering::SeqCst);

    let monitor = MouseMonitor::global();
    monitor.clear_user_override();
    monitor.set_ai_controlling(false);

    let _guard = RunningTurnGuard {
        app: app.clone(),
        state: Arc::clone(state),
    };

    sync_overlay_bounds_and_emit(app);
    emit_overlay_and_main(
        app,
        "windive://overlay-active",
        json!({ "active": true, "status": "Observing screen..." }),
    );
    emit_overlay_and_main(app, "windive://mouse-state", monitor.snapshot());

    let provider = *state.active_provider.lock().unwrap();
    let model = state.active_model.lock().unwrap().clone();
    let custom_acp = state.custom_acp_cmd.lock().unwrap().clone();
    let custom_acp_opt = if custom_acp.trim().is_empty() {
        None
    } else {
        Some(custom_acp)
    };

    let (consented, safety_privacy) = {
        let cfg = state.config.lock().unwrap();
        (cfg.permissions.computer_use_consented, cfg.safety_privacy.clone())
    };

    let mut previous_outcomes: Vec<ActionOutcome> = Vec::new();
    let mut executed_actions: Vec<DesktopAction> = Vec::new();
    let mut extra_notes: Vec<String> = Vec::new();
    let mut final_message = String::new();
    let mut provider_used = provider.display_name().to_string();
    let mut model_used = model.clone();
    let mut local_only = false;
    let mut pending_confirmation: Option<PendingAction> = None;
    let mut ground_truth_summary: Option<String> = None;
    let mut cancelled = false;
    let mut user_took_over = false;

    let conversation_history: Vec<MemoryEntry> = state
        .memory
        .recent_turns(6)
        .map(|mut v| {
            v.reverse();
            v
        })
        .unwrap_or_default();

    for step in 0..MAX_AUTONOMOUS_STEPS {
        if state.cancel_turn.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        if monitor.is_user_override_active() {
            user_took_over = true;
            break;
        }

        let (mut fg_hwnd, active_window_title, active_process) = resolve_target_window(state);
        let is_local_fast_path = step == 0 && LocalIntent::parse(&prompt).is_some();

        if SafetyPolicy::is_blocked_app(active_process.as_deref(), &safety_privacy)
            && (!is_local_fast_path || share_screen)
        {
            let proc_name = active_process
                .as_deref()
                .unwrap_or("protected application");
            let blocked_msg = format!(
                "Blocked by privacy policy for {proc_name}: screen capture and desktop automation are disabled."
            );
            if step == 0 {
                return Ok(TurnResponse {
                    id: Uuid::new_v4().to_string(),
                    message: blocked_msg,
                    actions: Vec::new(),
                    pending_confirmation: None,
                    provider_used,
                    model_used,
                    local_only: true,
                    ground_truth_summary: None,
                    blocked_by_permission: None,
                });
            }
            final_message = blocked_msg;
            break;
        }

        let (captured, open_windows, ui_tree, ui_elements, browser_context) = if is_local_fast_path
        {
            (None, Vec::new(), None, Vec::new(), None)
        } else {
            if share_screen {
                let perm_report =
                    inspect_permissions(consented, (fg_hwnd != 0).then_some(fg_hwnd));
                if !has_capture_permission(&perm_report) {
                    let _ = app.emit("windive://permission-needed", &perm_report);
                    return Ok(blocked_turn_response(
                        &perm_report,
                        provider_used,
                        model_used,
                        "Screen capture or interactive desktop session permission is required before WinDive can view your screen.",
                    ));
                }
            }

            let cap = if share_screen {
                Some(
                    tokio::task::spawn_blocking(ScreenCapture::capture_virtual_screen_base64)
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            let windows = tokio::task::spawn_blocking(WindowContext::list_visible_windows)
                .await
                .unwrap_or_default();
            let proc_for_uia = active_process.clone();
            let title_for_uia = active_window_title.clone();
            let uia_snap = tokio::task::spawn_blocking(move || {
                UiAutomationReader::read_foreground_snapshot(
                    fg_hwnd,
                    80,
                    proc_for_uia.as_deref(),
                    title_for_uia.as_deref(),
                )
            })
            .await
            .unwrap_or_default();
            (
                cap,
                windows,
                uia_snap.ui_tree,
                uia_snap.elements,
                uia_snap.browser_context,
            )
        };

        let (scr_x, scr_y, scr_w, scr_h) = match &captured {
            Some(c) => (c.screen_x, c.screen_y, c.width, c.height),
            None => WindowContext::virtual_screen_bounds(),
        };

        let req = TurnRequest {
            prompt: prompt.clone(),
            provider,
            model: Some(model.clone()),
            share_screen,
            screenshot_base64: captured.as_ref().map(|c| c.base64_png.clone()),
            active_window_title,
            active_process: active_process.clone(),
            screen_x: Some(scr_x),
            screen_y: Some(scr_y),
            screen_width: Some(scr_w),
            screen_height: Some(scr_h),
            image_width: captured.as_ref().map(|c| c.image_width),
            image_height: captured.as_ref().map(|c| c.image_height),
            open_windows,
            ui_tree,
            browser_context,
            ui_elements: ui_elements.clone(),
            conversation_history: conversation_history.clone(),
            step_index: step,
            max_steps: MAX_AUTONOMOUS_STEPS,
            previous_outcomes: previous_outcomes.clone(),
        };

        if let Some(gt) = summarize_ground_truth(&req) {
            ground_truth_summary = Some(gt);
        }

        if step == 0 {
            let trimmed_lower = prompt.trim().to_ascii_lowercase();
            if matches!(
                trimmed_lower.as_str(),
                "open windive settings"
                    | "open app settings"
                    | "windive settings"
                    | "show windive settings"
                    | "show settings"
            ) {
                show_main_window(app, true);
                let _ = app.emit("windive://open-settings", ());
                final_message = "Opened WinDive Settings.".to_string();
                local_only = true;
                break;
            }
            if let Some(target_label) = trimmed_lower
                .strip_prefix("click ")
                .or_else(|| trimmed_lower.strip_prefix("press "))
                .or_else(|| trimmed_lower.strip_prefix("tap "))
                .map(str::trim)
                .filter(|t| !t.is_empty() && !t.contains('?'))
            {
                let clean_target = target_label
                    .trim_start_matches("on ")
                    .trim_start_matches("the ")
                    .trim_end_matches(" button")
                    .trim();
                if let Some(matched) = find_uia_element_by_label(&ui_elements, clean_target) {
                    let click_action = DesktopAction::ClickElement {
                        element_index: matched.index,
                        button: Some("left".to_string()),
                        double_click: Some(false),
                    };
                    monitor.clear_user_override();
                    monitor.set_ai_controlling(true);
                    let click_res =
                        execute_mapped_action(app, state, &click_action, fg_hwnd, &ui_elements)
                            .await;
                    monitor.set_ai_controlling(false);
                    let exec_res = click_res?;
                    if exec_res.user_took_over || monitor.is_user_override_active() {
                        user_took_over = true;
                    } else {
                        let display = if matched.name.is_empty() {
                            clean_target.to_string()
                        } else {
                            matched.name.clone()
                        };
                        final_message = format!("Clicked \"{display}\".");
                        local_only = true;
                    }
                    break;
                }
            }
        }

        let step_result = tokio::select! {
            res = ProviderRouter::execute_step(&req, custom_acp_opt.as_deref()) => Ok(res),
            _ = wait_for_cancel(&state.cancel_turn, &state.cancel_notify) => Err(StepRaceAbort::Cancelled),
        };

        let res = match step_result {
            Ok(res) => res,
            Err(StepRaceAbort::Cancelled) => {
                cancelled = true;
                break;
            }
            Err(StepRaceAbort::Takeover) => {
                user_took_over = true;
                break;
            }
        };

        let (decision, step_provider, step_model, step_local) =
            res.map_err(|e| e.to_string())?;
        provider_used = step_provider;
        model_used = step_model;
        local_only = step_local;

        let step_label = if !decision.status_label.trim().is_empty() {
            decision.status_label.trim().to_string()
        } else if let Some(first_action) = decision.actions.first() {
            format_action_label(first_action)
        } else if decision.done {
            "Done".to_string()
        } else {
            "Working...".to_string()
        };

        emit_overlay_and_main(
            app,
            "windive://step-status",
            json!({ "step": step + 1, "label": step_label }),
        );

        if !decision.annotations.is_empty() {
            let mapped_annotations: Vec<ScreenAnnotation> = decision
                .annotations
                .iter()
                .map(|ann| resolve_annotation_for_screen(ann, captured.as_ref()))
                .collect();
            let _ = app.emit_to(
                "overlay",
                "windive://overlay-annotations",
                json!({ "annotations": mapped_annotations }),
            );
        }

        if !decision.message.trim().is_empty() {
            final_message = decision.message.trim().to_string();
        }
        append_respond_text(&mut final_message, &decision.actions);

        monitor.clear_user_override();
        monitor.set_ai_controlling(true);
        let mut executed_count = 0usize;
        for raw_action in &decision.actions {
            if state.cancel_turn.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            if monitor.is_user_override_active() {
                user_took_over = true;
                break;
            }

            let action = resolve_action_for_screen(raw_action, captured.as_ref());

            fg_hwnd = refresh_external_hwnd(fg_hwnd);
            let current_fg_proc = if fg_hwnd != 0 {
                WindowContext::window_process_name(fg_hwnd).or_else(|| active_process.clone())
            } else {
                active_process.clone()
            };

            if SafetyPolicy::is_blocked_app(current_fg_proc.as_deref(), &safety_privacy)
                && !matches!(
                    action,
                    DesktopAction::Respond { .. }
                        | DesktopAction::ClearAnnotations
                        | DesktopAction::KeyUp { .. }
                )
            {
                let _ = InputController::release_all_held_inputs();
                let proc_name = current_fg_proc
                    .as_deref()
                    .unwrap_or("protected application");
                final_message = format!(
                    "Blocked by privacy policy for {proc_name}: desktop input is refused."
                );
                cancelled = true;
                break;
            }

            if action_requires_computer_use_input(&action) {
                let perm_report =
                    inspect_permissions(consented, (fg_hwnd != 0).then_some(fg_hwnd));
                if !has_input_permission(&perm_report) {
                    let _ = InputController::release_all_held_inputs();
                    let _ = app.emit("windive://permission-needed", &perm_report);
                    return Ok(blocked_turn_response(
                        &perm_report,
                        provider_used,
                        model_used,
                        &describe_missing_input_permission(&perm_report),
                    ));
                }
            }

            let target_element = match &action {
                DesktopAction::ClickElement { element_index, .. } => ui_elements
                    .iter()
                    .find(|el| el.index == *element_index)
                    .or_else(|| ui_elements.get(*element_index))
                    .cloned(),
                _ => None,
            };

            let safety_ctx = SafetyContext {
                active_process: current_fg_proc.clone(),
                target_element,
                safety_privacy: &safety_privacy,
            };
            let risk = SafetyPolicy::evaluate_with_context(&action, &safety_ctx);
            if risk == RiskLevel::RequiresConfirmation {
                let pending = PendingAction {
                    id: Uuid::new_v4().to_string(),
                    summary: SafetyPolicy::describe_risk_with_context(&action, &safety_ctx),
                    action: action.clone(),
                    risk,
                };
                state
                    .pending_actions
                    .lock()
                    .unwrap()
                    .insert(pending.id.clone(), pending.clone());
                if final_message.is_empty() {
                    final_message = pending.summary.clone();
                }
                pending_confirmation = Some(pending);
                break;
            }

            let action_label = format_action_label(&action);
            match execute_mapped_action(app, state, &action, fg_hwnd, &ui_elements).await {
                Ok(exec_res) => {
                    if exec_res.user_took_over || monitor.is_user_override_active() {
                        let _ = InputController::release_all_held_inputs();
                        state.cancel_turn.store(true, Ordering::SeqCst);
                        user_took_over = true;
                        previous_outcomes.push(ActionOutcome {
                            action_label,
                            succeeded: false,
                            detail: "Stopped: user took over cursor".to_string(),
                        });
                        break;
                    }
                    if let Some(note) = exec_res.user_note {
                        extra_notes.push(note);
                    }
                    previous_outcomes.push(ActionOutcome {
                        action_label,
                        succeeded: true,
                        detail: exec_res.outcome_detail,
                    });
                    if exec_res.counts_as_action {
                        executed_count += 1;
                    }
                    executed_actions.push(action);
                }
                Err(err) => {
                    previous_outcomes.push(ActionOutcome {
                        action_label,
                        succeeded: false,
                        detail: err,
                    });
                }
            }
        }

        if cancelled || user_took_over || pending_confirmation.is_some() {
            break;
        }
        monitor.set_ai_controlling(false);

        if (decision.done && !decision.needs_verification) || executed_count == 0 {
            break;
        }

        match sleep_or_cancel_or_takeover(
            VERIFY_SCREEN_DELAY_MS,
            &state.cancel_turn,
            &state.cancel_notify,
        )
        .await
        {
            SleepOutcome::Elapsed => {}
            SleepOutcome::Cancelled => {
                cancelled = true;
                break;
            }
            SleepOutcome::Takeover => {
                user_took_over = true;
                break;
            }
        }
    }

    let final_message = finalize_turn_message(
        final_message,
        &extra_notes,
        &previous_outcomes,
        user_took_over,
        cancelled,
    );

    let resp = TurnResponse {
        id: Uuid::new_v4().to_string(),
        message: final_message,
        actions: executed_actions,
        pending_confirmation,
        provider_used,
        model_used,
        local_only,
        ground_truth_summary,
        blocked_by_permission: None,
    };

    let _ = state
        .memory
        .add_turn(&prompt, &resp.message, &resp.provider_used);

    Ok(resp)
}

#[tauri::command]
async fn submit_prompt(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    prompt: String,
    share_screen: bool,
) -> Result<TurnResponse, String> {
    execute_turn_internal(&app, &state, prompt, share_screen).await
}

#[tauri::command]
async fn confirm_pending_action(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    action_id: String,
) -> Result<String, String> {
    let pending = state
        .pending_actions
        .lock()
        .unwrap()
        .remove(&action_id)
        .ok_or_else(|| "Pending action not found or already resolved.".to_string())?;

    let fg_hwnd = refresh_external_hwnd(*state.last_foreground_hwnd.lock().unwrap());
    let active_process = if fg_hwnd != 0 {
        WindowContext::window_process_name(fg_hwnd)
    } else {
        state.last_external_process.lock().unwrap().clone()
    };

    let (consented, safety_privacy) = {
        let cfg = state.config.lock().unwrap();
        (cfg.permissions.computer_use_consented, cfg.safety_privacy.clone())
    };

    if SafetyPolicy::is_blocked_app(active_process.as_deref(), &safety_privacy)
        && !matches!(
            pending.action,
            DesktopAction::Respond { .. }
                | DesktopAction::ClearAnnotations
                | DesktopAction::KeyUp { .. }
        )
    {
        return Err(format!(
            "Blocked by privacy policy for {}.",
            active_process.as_deref().unwrap_or("protected application")
        ));
    }

    if action_requires_computer_use_input(&pending.action) {
        let perm_report = inspect_permissions(consented, (fg_hwnd != 0).then_some(fg_hwnd));
        if !has_input_permission(&perm_report) {
            let _ = app.emit("windive://permission-needed", &perm_report);
            return Err(describe_missing_input_permission(&perm_report));
        }
    }

    let ui_elements = if matches!(pending.action, DesktopAction::ClickElement { .. }) {
        UiAutomationReader::read_foreground_snapshot(fg_hwnd, 80, active_process.as_deref(), None)
            .elements
    } else {
        Vec::new()
    };

    state.cancel_turn.store(false, Ordering::SeqCst);
    let monitor = MouseMonitor::global();
    monitor.clear_user_override();
    monitor.set_ai_controlling(false);
    let res = execute_mapped_action(&app, &state, &pending.action, fg_hwnd, &ui_elements).await;
    let _ = InputController::release_all_held_inputs();
    let took_over = monitor.is_user_override_active();
    monitor.set_ai_controlling(false);
    emit_overlay_and_main(&app, "windive://mouse-state", monitor.snapshot());

    let exec_res = res?;
    if exec_res.user_took_over || took_over {
        return Err("Action stopped because you moved the mouse.".to_string());
    }
    if state.cancel_turn.load(Ordering::SeqCst)
        || exec_res.outcome_detail.eq_ignore_ascii_case("Interrupted")
    {
        return Err("Confirmed action was interrupted before completion.".to_string());
    }
    Ok(exec_res
        .user_note
        .unwrap_or_else(|| format!("Executed: {}", pending.summary)))
}

#[tauri::command]
fn cancel_pending_action(
    state: State<'_, Arc<AppState>>,
    action_id: String,
) -> Result<(), String> {
    state.pending_actions.lock().unwrap().remove(&action_id);
    Ok(())
}

fn find_uia_element_by_label<'a>(
    elements: &'a [UiElementInfo],
    query: &str,
) -> Option<&'a UiElementInfo> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    elements
        .iter()
        .find(|el| el.name.trim().eq_ignore_ascii_case(&q))
        .or_else(|| {
            elements
                .iter()
                .find(|el| el.name.to_ascii_lowercase().starts_with(&q))
        })
        .or_else(|| {
            elements
                .iter()
                .find(|el| el.name.to_ascii_lowercase().contains(&q))
        })
}

async fn transcribe_windows_speech(wav_bytes: &[u8]) -> Result<String, String> {
    let wav_owned = wav_bytes.to_vec();
    tokio::task::spawn_blocking(move || {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let temp_path = std::env::temp_dir().join(format!("windive-stt-{}.wav", Uuid::new_v4()));
        std::fs::write(&temp_path, &wav_owned).map_err(|e| e.to_string())?;
        let escaped_path = temp_path.to_string_lossy().replace('\'', "''");
        let ps_script = format!(
            "Add-Type -AssemblyName System.Speech; \
             $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine; \
             $rec.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar)); \
             $rec.SetInputToWaveFile('{escaped_path}'); \
             $parts = @(); \
             while ($true) {{ \
               $r = $rec.Recognize(); \
               if ($null -eq $r) {{ break }}; \
               if ($r.Text) {{ $parts += $r.Text }} \
             }}; \
             $rec.Dispose(); \
             [Console]::Out.Write(($parts -join ' ').Trim())"
        );

        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        let _ = std::fs::remove_file(&temp_path);

        let out = output.map_err(|e| format!("Windows Speech failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "Windows Speech Recognition returned an error.".to_string()
            } else {
                err
            });
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            Err("No speech recognized. Speak clearly or add a Groq/Gemini/OpenAI key in Settings for higher accuracy.".to_string())
        } else {
            Ok(text)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn transcribe_wav_for_state(state: &Arc<AppState>, wav_bytes: &[u8]) -> Result<String, String> {
    let stt_mode = *state.stt_mode.lock().unwrap();
    let stt_model = state.stt_model.lock().unwrap().clone();
    let local_path = state.local_stt_path.lock().unwrap().clone();
    let active_provider = *state.active_provider.lock().unwrap();

    match stt_mode {
        SttMode::Auto => {
            let candidates = auto_stt_candidates(active_provider);
            let mut last_err = String::new();
            for (resolved_mode, api_key) in candidates {
                let res = match resolved_mode {
                    SttMode::GroqWhisper => {
                        transcribe_groq_whisper(&api_key, resolved_mode.default_model(), wav_bytes)
                            .await
                    }
                    SttMode::GeminiAudio => {
                        transcribe_gemini_audio(&api_key, resolved_mode.default_model(), wav_bytes)
                            .await
                    }
                    SttMode::OpenAiWhisper => {
                        transcribe_openai_whisper(
                            &api_key,
                            resolved_mode.default_model(),
                            wav_bytes,
                        )
                        .await
                    }
                    _ => transcribe_local_cli(&local_path, wav_bytes).await,
                };
                match res {
                    Ok(text) => return Ok(text),
                    Err(e) => {
                        last_err = e.to_string();
                    }
                }
            }
            if let Ok(local_text) = transcribe_local_cli(&local_path, wav_bytes).await {
                if !local_text.trim().is_empty() {
                    return Ok(local_text);
                }
            }
            match transcribe_windows_speech(wav_bytes).await {
                Ok(win_text) => Ok(win_text),
                Err(win_err) => {
                    if last_err.is_empty() {
                        Err(win_err)
                    } else {
                        Err(format!("{last_err} (Windows Speech fallback: {win_err})"))
                    }
                }
            }
        }
        SttMode::GroqWhisper => {
            let api_key = SecretStore::get_secret(&api_key_secret_name(ProviderKind::Groq))
                .map_err(|e| e.to_string())?
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    "Groq API key is required for Groq Whisper STT. Add it in Agent settings."
                        .to_string()
                })?;
            transcribe_groq_whisper(&api_key, &stt_model, wav_bytes)
                .await
                .map_err(|e| e.to_string())
        }
        SttMode::GeminiAudio => {
            let api_key = SecretStore::get_secret(&api_key_secret_name(ProviderKind::Gemini))
                .map_err(|e| e.to_string())?
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    "Gemini API key is required for Google Gemini Voice-to-Text. Add it in Agent settings."
                        .to_string()
                })?;
            match transcribe_gemini_audio(&api_key, &stt_model, wav_bytes).await {
                Ok(text) => Ok(text),
                Err(gemini_err) => {
                    if let Ok(Some(groq_key)) =
                        SecretStore::get_secret(&api_key_secret_name(ProviderKind::Groq))
                    {
                        if !groq_key.trim().is_empty() {
                            return transcribe_groq_whisper(
                                groq_key.trim(),
                                SttMode::GroqWhisper.default_model(),
                                wav_bytes,
                            )
                            .await
                            .map_err(|groq_err| {
                                format!(
                                    "Gemini STT failed ({}); Groq fallback also failed ({})",
                                    gemini_err, groq_err
                                )
                            });
                        }
                    }
                    Err(gemini_err.to_string())
                }
            }
        }
        SttMode::OpenAiWhisper => {
            let api_key = SecretStore::get_secret(&api_key_secret_name(ProviderKind::OpenAi))
                .map_err(|e| e.to_string())?
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    "OpenAI API key is required for OpenAI Voice-to-Text. Add it in Agent settings."
                        .to_string()
                })?;
            transcribe_openai_whisper(&api_key, &stt_model, wav_bytes)
                .await
                .map_err(|e| e.to_string())
        }
        SttMode::LocalCli => transcribe_local_cli(&local_path, wav_bytes)
            .await
            .map_err(|e| e.to_string()),
    }
}

#[tauri::command]
fn start_voice_recording(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if !state.app_enabled.load(Ordering::SeqCst) {
        return Err(TURNED_OFF_MSG.to_string());
    }
    let mut guard = state.mic_recorder.lock().unwrap();
    if guard.is_some() {
        return Ok(());
    }
    let recorder = MicRecorder::start().map_err(|e| e.to_string())?;
    *guard = Some(recorder);
    Ok(())
}

#[tauri::command]
async fn stop_voice_and_transcribe(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let mut recorder = state
        .mic_recorder
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| "No active voice recording.".to_string())?;

    let wav_bytes = recorder.stop_and_encode_wav().map_err(|e| e.to_string())?;
    transcribe_wav_for_state(&state, &wav_bytes).await
}

#[tauri::command]
fn save_voice_settings(
    state: State<'_, Arc<AppState>>,
    mode: SttMode,
    stt_model: String,
    local_stt_path: String,
) -> Result<(), String> {
    *state.stt_mode.lock().unwrap() = mode;
    let chosen_model = if stt_model.trim().is_empty() {
        mode.default_model().to_string()
    } else {
        stt_model.trim().to_string()
    };
    *state.stt_model.lock().unwrap() = chosen_model.clone();

    let trimmed_local = local_stt_path.trim().to_string();
    if !trimmed_local.is_empty() {
        *state.local_stt_path.lock().unwrap() = trimmed_local.clone();
    }

    {
        let mut cfg = state.config.lock().unwrap();
        cfg.stt_mode = Some(mode);
        cfg.stt_model = Some(chosen_model);
        if !trimmed_local.is_empty() {
            cfg.local_stt_path = Some(trimmed_local);
        }
        let _ = cfg.save_default();
    }
    Ok(())
}

fn downmix_and_resample(
    data: &[f32],
    channels: usize,
    src_rate: u32,
    dst_rate: u32,
) -> Vec<f32> {
    if data.is_empty() || channels == 0 {
        return Vec::new();
    }
    let mono: Vec<f32> = if channels == 1 {
        data.to_vec()
    } else {
        data.chunks(channels)
            .map(|frame| frame.iter().copied().sum::<f32>() / frame.len() as f32)
            .collect()
    };

    if src_rate == dst_rate || src_rate == 0 || dst_rate == 0 {
        return mono;
    }

    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((mono.len() as f64) / ratio).floor().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = mono[idx.min(mono.len() - 1)];
        let s1 = mono[(idx + 1).min(mono.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

fn encode_pcm16_wav_samples(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, String> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: WavSampleFormat::Int,
    };
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut buf, spec).map_err(|e| e.to_string())?;
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            let sample_i16 = (clamped * i16::MAX as f32) as i16;
            writer.write_sample(sample_i16).map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
    }
    Ok(buf.into_inner())
}

#[tauri::command]
async fn start_hands_free_voice(
    state: State<'_, Arc<AppState>>,
    app: AppHandle,
) -> Result<(), String> {
    if !state.app_enabled.load(Ordering::SeqCst) {
        return Err(TURNED_OFF_MSG.to_string());
    }
    {
        if *state.is_hands_free.lock().unwrap() {
            return Ok(());
        }
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop_flag);
    let stop_loop = Arc::clone(&stop_flag);

    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<f32>>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    std::thread::spawn(move || {
        let host = cpal::default_host();
        let Some(device) = host.default_input_device() else {
            let _ = ready_tx.send(Err("No default audio input device found".to_string()));
            return;
        };
        let supported_config = match device.default_input_config() {
            Ok(cfg) => cfg,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Failed to get default input config: {e}")));
                return;
            }
        };

        let sample_format = supported_config.sample_format();
        let config: StreamConfig = supported_config.into();
        let channels = config.channels as usize;
        let src_rate = config.sample_rate.0;

        let pending_buf = Arc::new(Mutex::new(Vec::<f32>::new()));
        let push_samples = move |mono_in: &[f32]| {
            let resampled = downmix_and_resample(mono_in, channels, src_rate, HANDS_FREE_SAMPLE_RATE);
            if resampled.is_empty() {
                return;
            }
            if let Ok(mut buf) = pending_buf.lock() {
                buf.extend_from_slice(&resampled);
                while buf.len() >= HANDS_FREE_CHUNK_SAMPLES {
                    let chunk: Vec<f32> = buf.drain(..HANDS_FREE_CHUNK_SAMPLES).collect();
                    let _ = chunk_tx.send(chunk);
                }
            }
        };

        let err_fn = |err| {
            tracing::error!("Hands-free audio stream error: {err}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _| push_samples(data),
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    let converted: Vec<f32> =
                        data.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
                    push_samples(&converted);
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    let converted: Vec<f32> = data
                        .iter()
                        .map(|&s| (s as f32 - 32768.0) / 32768.0)
                        .collect();
                    push_samples(&converted);
                },
                err_fn,
                None,
            ),
            other => {
                let _ = ready_tx.send(Err(format!("Unsupported sample format: {other:?}")));
                return;
            }
        };

        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Failed to build input stream: {e}")));
                return;
            }
        };

        if let Err(e) = stream.play() {
            let _ = ready_tx.send(Err(format!("Failed to start input stream: {e}")));
            return;
        }

        let _ = ready_tx.send(Ok(()));

        while !stop_thread.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(25));
        }
        drop(stream);
    });

    ready_rx
        .recv()
        .map_err(|_| "Audio thread exited unexpectedly".to_string())??;

    *state.hands_free_stop.lock().unwrap() = Some(stop_flag);
    *state.is_hands_free.lock().unwrap() = true;

    let state_clone = Arc::clone(&state);
    tauri::async_runtime::spawn(async move {
        let mut vad = SpeechVAD::new(HANDS_FREE_SAMPLE_RATE);
        let mut preroll: VecDeque<Vec<f32>> = VecDeque::with_capacity(HANDS_FREE_PREROLL_CHUNKS + 1);
        let mut utterance: Vec<f32> = Vec::new();
        let mut in_speech = false;

        while let Some(chunk) = chunk_rx.recv().await {
            if stop_loop.load(Ordering::Relaxed)
                || !state_clone.app_enabled.load(Ordering::SeqCst)
            {
                break;
            }

            let ev = vad.process_frame(&chunk);
            match ev {
                Some(VadEvent::SpeechStart) => {
                    in_speech = true;
                    utterance.clear();
                    for pre in preroll.drain(..) {
                        utterance.extend_from_slice(&pre);
                    }
                    utterance.extend_from_slice(&chunk);
                }
                Some(VadEvent::UtteranceCompleted) => {
                    if in_speech {
                        utterance.extend_from_slice(&chunk);
                        in_speech = false;
                        let segment = std::mem::take(&mut utterance);

                        if let Ok(wav_bytes) =
                            encode_pcm16_wav_samples(&segment, HANDS_FREE_SAMPLE_RATE)
                        {
                            match transcribe_wav_for_state(&state_clone, &wav_bytes).await {
                                Ok(transcript) => {
                                    let trimmed = transcript.trim().to_string();
                                    if !trimmed.is_empty() {
                                        let _ = app.emit("windive://voice-transcript", &trimmed);
                                        let lower = trimmed.to_lowercase();
                                        if lower.contains("stop listening")
                                            || lower.contains("turn off")
                                        {
                                            stop_loop.store(true, Ordering::Relaxed);
                                            *state_clone.is_hands_free.lock().unwrap() = false;
                                            *state_clone.hands_free_stop.lock().unwrap() = None;
                                            let _ = app.emit("windive://hands-free-stopped", ());
                                            break;
                                        }
                                        let effective_share = {
                                            let requested = *state_clone.share_screen.lock().unwrap();
                                            state_clone
                                                .config
                                                .lock()
                                                .unwrap()
                                                .effective_share_screen(requested)
                                        };
                                        match execute_turn_internal(
                                            &app,
                                            &state_clone,
                                            trimmed,
                                            effective_share,
                                        )
                                        .await
                                        {
                                            Ok(resp) => {
                                                let _ =
                                                    app.emit("windive://hands-free-response", &resp);
                                            }
                                            Err(err) => {
                                                let _ = app.emit("windive://voice-error", err);
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    let _ = app.emit("windive://voice-error", err);
                                }
                            }
                        }
                    }
                }
                _ => {
                    if in_speech {
                        utterance.extend_from_slice(&chunk);
                    } else {
                        if preroll.len() >= HANDS_FREE_PREROLL_CHUNKS {
                            preroll.pop_front();
                        }
                        preroll.push_back(chunk);
                    }
                }
            }
        }

        *state_clone.is_hands_free.lock().unwrap() = false;
        *state_clone.hands_free_stop.lock().unwrap() = None;
    });

    Ok(())
}

#[tauri::command]
fn stop_hands_free_voice(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if let Some(flag) = state.hands_free_stop.lock().unwrap().take() {
        flag.store(true, Ordering::Relaxed);
    }
    *state.is_hands_free.lock().unwrap() = false;
    Ok(())
}

#[tauri::command]
fn test_mic() -> Result<String, String> {
    let devices = MicRecorder::list_input_devices();
    if devices.is_empty() {
        Err("No audio input devices detected.".to_string())
    } else {
        Ok(format!("Detected {} input(s): {}", devices.len(), devices.join(", ")))
    }
}

#[tauri::command]
fn get_memory_entries(
    state: State<'_, Arc<AppState>>,
    limit: usize,
) -> Result<Vec<MemoryEntry>, String> {
    state.memory.recent_turns(limit).map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_memory_entries(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.memory.clear().map_err(|e| e.to_string())
}

#[tauri::command]
fn run_doctor(state: State<'_, Arc<AppState>>, app: AppHandle) -> DoctorReport {
    let mut checks = Vec::new();

    // 1. Windows OS & Foreground context
    let fg = WindowContext::get_foreground_window();
    let last_ext_proc = state.last_external_process.lock().unwrap().clone();
    let last_ext_title = state.last_external_title.lock().unwrap().clone();
    let target_summary = match (last_ext_proc, last_ext_title) {
        (Some(proc_name), Some(title)) => format!("Target: {} — {}", proc_name, title),
        (Some(proc_name), None) => format!("Target: {}", proc_name),
        _ => "Target: none recorded yet".to_string(),
    };
    checks.push(DoctorCheck {
        name: "Windows OS Bridge".to_string(),
        ok: true,
        detail: match fg {
            Some(info) => format!(
                "Win32 active ({} — {}) | {}",
                info.process_name, info.title, target_summary
            ),
            None => format!("Win32 active | {}", target_summary),
        },
    });

    // 2. WebView2 / Main & Overlay Windows
    let win_ok = app.get_webview_window("main").is_some();
    let overlay_ok = app.get_webview_window("overlay").is_some();
    checks.push(DoctorCheck {
        name: "WebView2 Floating Island".to_string(),
        ok: win_ok && overlay_ok,
        detail: match (win_ok, overlay_ok) {
            (true, true) => "Main island & click-through overlay active".to_string(),
            (true, false) => "Main island active; overlay window missing".to_string(),
            (false, _) => "Main window handle missing".to_string(),
        },
    });

    // 3. Screen Capture (GDI / WGC) & Mouse Monitor Hook
    let (cap_ok, cap_detail) = probe_capture_capability();
    checks.push(DoctorCheck {
        name: "Screen Capture (GDI / WGC)".to_string(),
        ok: cap_ok,
        detail: cap_detail,
    });

    let hook_ok = is_hook_running();
    checks.push(DoctorCheck {
        name: "Mouse Monitor (WH_MOUSE_LL)".to_string(),
        ok: hook_ok,
        detail: if hook_ok {
            "Low-level physical-vs-synthetic mouse hook active".to_string()
        } else {
            "Low-level mouse hook is not running".to_string()
        },
    });

    // 4. Windows Permissions (Session, ScreenCapture, Microphone, UIPI, ComputerUseConsent)
    let consented = state.config.lock().unwrap().permissions.computer_use_consented;
    let target_hwnd = resolve_permission_target_hwnd(&state);
    let perm_report = inspect_permissions(consented, target_hwnd);
    for item in perm_report.items {
        checks.push(DoctorCheck {
            name: format!("Permission: {}", item.label),
            ok: item.granted,
            detail: item.detail,
        });
    }

    // 5. Audio Input Devices
    let inputs = MicRecorder::list_input_devices();
    checks.push(DoctorCheck {
        name: "Audio Input (WASAPI)".to_string(),
        ok: !inputs.is_empty(),
        detail: if inputs.is_empty() {
            "No microphone found".to_string()
        } else {
            inputs.join(", ")
        },
    });

    // 6. Voice-to-Text (STT) Readiness
    let stt_mode = *state.stt_mode.lock().unwrap();
    let stt_model = state.stt_model.lock().unwrap().clone();
    let local_stt = state.local_stt_path.lock().unwrap().clone();
    let active_provider = *state.active_provider.lock().unwrap();
    let (stt_ok, stt_detail) = match stt_mode {
        SttMode::Auto => {
            let candidates = auto_stt_candidates(active_provider);
            if let Some((primary, _)) = candidates.first() {
                let fallbacks: Vec<String> = candidates
                    .iter()
                    .skip(1)
                    .map(|(m, _)| format!("{:?}", m))
                    .collect();
                let fallback_note = if fallbacks.is_empty() {
                    String::new()
                } else {
                    format!(" (fallback: {})", fallbacks.join(", "))
                };
                (
                    true,
                    format!(
                        "Auto -> {:?} ({}){}",
                        primary,
                        primary.default_model(),
                        fallback_note
                    ),
                )
            } else {
                (
                    false,
                    "Auto: save a Groq, Gemini, or OpenAI key in Agent settings".to_string(),
                )
            }
        }
        SttMode::GroqWhisper => {
            let ok = SecretStore::has_secret(&api_key_secret_name(ProviderKind::Groq));
            (
                ok,
                if ok {
                    format!("Groq Whisper ready ({})", stt_model)
                } else {
                    "Groq API key missing".to_string()
                },
            )
        }
        SttMode::GeminiAudio => {
            let ok = SecretStore::has_secret(&api_key_secret_name(ProviderKind::Gemini));
            (
                ok,
                if ok {
                    format!("Gemini Voice-to-Text ready ({})", stt_model)
                } else {
                    "Gemini API key missing".to_string()
                },
            )
        }
        SttMode::OpenAiWhisper => {
            let ok = SecretStore::has_secret(&api_key_secret_name(ProviderKind::OpenAi));
            (
                ok,
                if ok {
                    format!("OpenAI Voice-to-Text ready ({})", stt_model)
                } else {
                    "OpenAI API key missing".to_string()
                },
            )
        }
        SttMode::LocalCli => {
            let ok = !local_stt.trim().is_empty();
            (ok, format!("Local CLI: {}", local_stt))
        }
    };
    checks.push(DoctorCheck {
        name: "Voice-to-Text (STT)".to_string(),
        ok: stt_ok,
        detail: stt_detail,
    });

    // 7. Configured Direct API Keys
    let configured_apis: Vec<&str> = ProviderKind::all()
        .iter()
        .filter(|k| k.is_direct_api() && SecretStore::has_secret(&api_key_secret_name(**k)))
        .map(|k| k.display_name())
        .collect();
    checks.push(DoctorCheck {
        name: "Direct API Keys".to_string(),
        ok: !configured_apis.is_empty(),
        detail: if configured_apis.is_empty() {
            "No API keys saved in Credential Manager".to_string()
        } else {
            format!("Connected: {}", configured_apis.join(", "))
        },
    });

    // 8. Individual CLI & ACP Agents
    for (kind, ok, detail) in detect_installed_clis() {
        if kind != ProviderKind::Acp {
            checks.push(DoctorCheck {
                name: format!("CLI: {}", kind.display_name()),
                ok,
                detail,
            });
        }
    }
    for agent in detect_acp_agents() {
        checks.push(DoctorCheck {
            name: format!("ACP: {}", agent.name),
            ok: agent.detected,
            detail: agent.detail,
        });
    }

    DoctorReport { checks }
}

#[tauri::command]
fn resize_island(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window
            .set_size(Size::Logical(LogicalSize::new(width, height)))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn show_main_window(app: &AppHandle, focus: bool) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        if focus {
            let _ = win.set_focus();
        }
    }
}

pub fn run() {
    tauri::Builder::default()
        .manage(Arc::new(AppState::new()))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let ctrl_space = Shortcut::new(Some(Modifiers::CONTROL), Code::Space);
                    let ctrl_shift_j =
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyJ);
                    let ctrl_shift_p =
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
                    let ctrl_shift_h =
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyH);
                    let ctrl_shift_q =
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyQ);
                    let escape = Shortcut::new(None, Code::Escape);

                    if shortcut == &ctrl_space {
                        let state = app.state::<Arc<AppState>>();
                        if state.app_enabled.load(Ordering::SeqCst) {
                            show_main_window(app, false);
                            let _ = app.emit("windive://toggle-voice", ());
                        }
                    } else if shortcut == &ctrl_shift_j {
                        show_main_window(app, true);
                        let _ = app.emit("windive://open-composer", ());
                    } else if shortcut == &ctrl_shift_p {
                        let state = app.state::<Arc<AppState>>();
                        let next = !state.app_enabled.load(Ordering::SeqCst);
                        apply_app_enabled(&state, app, next);
                        show_main_window(app, false);
                    } else if shortcut == &ctrl_shift_h {
                        toggle_main_window_visibility(app);
                    } else if shortcut == &ctrl_shift_q {
                        let state = app.state::<Arc<AppState>>();
                        perform_quit(&state, app);
                    } else if shortcut == &escape {
                        let state = app.state::<Arc<AppState>>();
                        trigger_cancel_active_turn(&state, app);
                        let _ = app.emit("windive://cancel", ());
                    }
                })
                .build(),
        )
        .setup(|app| {
            // Apply WS_EX_TOOLWINDOW & WDA_EXCLUDEFROMCAPTURE on main island window
            if let Some(main_window) = app.get_webview_window("main") {
                if let Ok(hwnd) = main_window.hwnd() {
                    let _ = WindowContext::apply_island_window_styles(hwnd.0 as isize);
                }
            }

            // Create full-screen virtual-desktop click-through overlay window for dedicated AI cursor & annotations
            let (virt_x, virt_y, virt_w, virt_h) = WindowContext::virtual_screen_bounds();
            let scale_factor = app
                .primary_monitor()
                .ok()
                .flatten()
                .map(|m| m.scale_factor())
                .unwrap_or(1.0);
            let logical_w = (virt_w.max(1) as f64) / scale_factor;
            let logical_h = (virt_h.max(1) as f64) / scale_factor;
            let logical_x = (virt_x as f64) / scale_factor;
            let logical_y = (virt_y as f64) / scale_factor;

            let overlay = WebviewWindowBuilder::new(
                app,
                "overlay",
                WebviewUrl::App("index.html?view=overlay".into()),
            )
            .title("WinDive Overlay")
            .position(logical_x, logical_y)
            .inner_size(logical_w, logical_h)
            .transparent(true)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focusable(false)
            .shadow(false)
            .resizable(false)
            .visible(true)
            .build()?;

            let _ = overlay.set_position(Position::Physical(PhysicalPosition::new(
                virt_x, virt_y,
            )));
            let _ = overlay.set_size(Size::Physical(PhysicalSize::new(
                virt_w.max(1) as u32,
                virt_h.max(1) as u32,
            )));
            let _ = overlay.set_ignore_cursor_events(true);
            if let Ok(hwnd) = overlay.hwnd() {
                let _ = WindowContext::apply_overlay_window_styles(hwnd.0 as isize);
            }

            let origin_handle = app.handle().clone();
            sync_overlay_bounds_and_emit(&origin_handle);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(600)).await;
                sync_overlay_bounds_and_emit(&origin_handle);
                tokio::time::sleep(Duration::from_millis(1200)).await;
                sync_overlay_bounds_and_emit(&origin_handle);
            });

            // Start real-time WH_MOUSE_LL monitor and emit windive://mouse-state updates
            if let Err(err) = MouseMonitor::global().start() {
                tracing::warn!("Failed to start global MouseMonitor: {err}");
            }
            let mouse_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let monitor = MouseMonitor::global();
                let notify = monitor.subscribe();
                let mut last_seq = monitor.sequence();
                let mut last_state = monitor.snapshot();
                let mut last_emit = tokio::time::Instant::now() - Duration::from_millis(100);

                loop {
                    tokio::select! {
                        _ = notify.notified() => {}
                        _ = tokio::time::sleep(Duration::from_millis(30)) => {}
                    }

                    let seq = monitor.sequence();
                    let snap = monitor.snapshot();
                    let important_change = snap.ai_controlling != last_state.ai_controlling
                        || snap.user_override_active != last_state.user_override_active
                        || snap.left_down != last_state.left_down
                        || snap.right_down != last_state.right_down
                        || snap.middle_down != last_state.middle_down;

                    if seq != last_seq || important_change {
                        if important_change || last_emit.elapsed() >= Duration::from_millis(30) {
                            emit_overlay_and_main(&mouse_handle, "windive://mouse-state", snap.clone());
                            last_seq = seq;
                            last_state = snap;
                            last_emit = tokio::time::Instant::now();
                        }
                    }
                }
            });

            // Poll active external foreground window every 400ms so actions target the user's real window
            let poll_state = app.state::<Arc<AppState>>().inner().clone();
            std::thread::spawn(move || loop {
                if let Some(info) = WindowContext::get_foreground_window() {
                    record_external_window(&poll_state, &info);
                }
                std::thread::sleep(Duration::from_millis(400));
            });

            // Register global shortcuts
            register_global_shortcuts(app.handle());

            // System Tray icon & menu
            let power_item = MenuItem::with_id(
                app,
                "power",
                "Turn On / Off (Ctrl+Shift+P)",
                true,
                None::<&str>,
            )?;
            let toggle_item = MenuItem::with_id(
                app,
                "toggle",
                "Show / Hide Island (Ctrl+Shift+H)",
                true,
                None::<&str>,
            )?;
            let settings_item =
                MenuItem::with_id(app, "settings", "Open Settings", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(
                app,
                "quit",
                "Quit WinDive (Ctrl+Shift+Q)",
                true,
                None::<&str>,
            )?;
            let menu =
                Menu::with_items(app, &[&power_item, &toggle_item, &settings_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ICON_ID)
                .menu(&menu)
                .tooltip("WinDive")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "power" => {
                        let state = app.state::<Arc<AppState>>();
                        let next = !state.app_enabled.load(Ordering::SeqCst);
                        apply_app_enabled(&state, app, next);
                    }
                    "toggle" => {
                        toggle_main_window_visibility(app);
                    }
                    "settings" => {
                        show_main_window(app, true);
                        let _ = app.emit("windive://open-settings", ());
                    }
                    "quit" => {
                        let state = app.state::<Arc<AppState>>();
                        perform_quit(&state, app);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main_window_visibility(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _ = tray_builder.build(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            get_app_config,
            update_safety_settings,
            list_provider_statuses,
            fetch_provider_models,
            list_acp_agents,
            test_cli_provider,
            connect_api_provider,
            remove_api_provider,
            select_provider,
            submit_prompt,
            cancel_active_turn,
            set_app_enabled,
            toggle_island_visibility,
            quit_app,
            confirm_pending_action,
            cancel_pending_action,
            start_voice_recording,
            stop_voice_and_transcribe,
            save_voice_settings,
            start_hands_free_voice,
            stop_hands_free_voice,
            test_mic,
            get_memory_entries,
            clear_memory_entries,
            run_doctor,
            resize_island,
            get_windows_permissions,
            request_windows_permission,
            set_computer_use_consent,
            get_mouse_monitor_state,
            resume_from_mouse_takeover,
            inspect_screen_context,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WinDive Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use windive_core::PermissionItem;

    #[test]
    fn respond_action_text_is_preserved_and_never_overwritten_by_completed_respond() {
        let mut msg = String::new();
        let actions = vec![DesktopAction::Respond {
            text: "Microsoft Edge is showing GitHub with the Sign in button visible.".to_string(),
        }];
        append_respond_text(&mut msg, &actions);

        let outcomes = vec![ActionOutcome {
            action_label: "Respond".to_string(),
            succeeded: true,
            detail: "Microsoft Edge is showing GitHub with the Sign in button visible.".to_string(),
        }];
        let finalized = finalize_turn_message(msg, &[], &outcomes, false, false);
        assert_eq!(
            finalized,
            "Microsoft Edge is showing GitHub with the Sign in button visible."
        );
        assert!(!finalized.contains("Completed: Respond"));

        // Even if message was somehow empty with only a Respond outcome, never emit "Completed: Respond"
        let fallback = finalize_turn_message(String::new(), &[], &outcomes, false, false);
        assert_eq!(fallback, "");

        // Non-Respond action still formats fallback normally
        let click_outcomes = vec![ActionOutcome {
            action_label: "Click (400, 200)".to_string(),
            succeeded: true,
            detail: "OK".to_string(),
        }];
        let click_fallback =
            finalize_turn_message(String::new(), &[], &click_outcomes, false, false);
        assert_eq!(click_fallback, "Completed: Click (400, 200)");
    }

    #[test]
    fn permission_gating_blocks_capture_and_input_when_required_permissions_missing() {
        let mut report = PermissionReport {
            all_required_granted: false,
            session_id: Some(1),
            integrity_level: "Medium".to_string(),
            is_elevated: false,
            target_requires_elevation: false,
            target_window_label: Some("Notepad".to_string()),
            items: vec![
                PermissionItem {
                    kind: PermissionKind::InteractiveSession,
                    label: "Interactive Desktop Session".to_string(),
                    granted: true,
                    required: true,
                    ..Default::default()
                },
                PermissionItem {
                    kind: PermissionKind::ScreenCapture,
                    label: "Screen Capture".to_string(),
                    granted: false,
                    required: true,
                    ..Default::default()
                },
                PermissionItem {
                    kind: PermissionKind::ComputerUseConsent,
                    label: "Desktop Control Consent".to_string(),
                    granted: false,
                    required: true,
                    ..Default::default()
                },
            ],
        };

        assert!(!has_capture_permission(&report));
        assert!(!has_input_permission(&report));
        assert!(describe_missing_input_permission(&report).contains("Consent"));

        let blocked = blocked_turn_response(
            &report,
            "Groq".to_string(),
            ProviderKind::Groq.default_model().to_string(),
            "Blocked",
        );
        assert!(blocked.blocked_by_permission.is_some());
        assert!(blocked.actions.is_empty());

        // Grant capture + consent, but set target_requires_elevation = true -> input still blocked!
        report.items[1].granted = true;
        report.items[2].granted = true;
        report.target_requires_elevation = true;
        assert!(has_capture_permission(&report));
        assert!(!has_input_permission(&report));
        assert!(describe_missing_input_permission(&report).contains("UAC"));

        // Verify all 10 desktop input actions require computer-use input permission
        assert!(action_requires_computer_use_input(&DesktopAction::Move { x: 1, y: 2 }));
        assert!(action_requires_computer_use_input(&DesktopAction::Click {
            x: 1,
            y: 2,
            button: None,
            double_click: None
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::Drag {
            from_x: 0,
            from_y: 0,
            to_x: 10,
            to_y: 10
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::TypeText {
            text: "hi".into()
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::Shortcut {
            keys: vec!["ctrl".into(), "c".into()]
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::Scroll { delta: -120 }));
        assert!(action_requires_computer_use_input(&DesktopAction::PressKey {
            key: "enter".into(),
            modifiers: None
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::KeyDown {
            key: "shift".into()
        }));
        assert!(action_requires_computer_use_input(&DesktopAction::KeyUp {
            key: "shift".into()
        }));
        assert!(action_requires_computer_use_input(
            &DesktopAction::ClickElement {
                element_index: 0,
                button: None,
                double_click: None
            }
        ));
        assert!(!action_requires_computer_use_input(&DesktopAction::Respond {
            text: "ok".into()
        }));
    }

    #[test]
    fn blocked_apps_policy_blocks_password_managers_and_allows_normal_apps() {
        let safety = SafetyPrivacyConfig::default();
        assert!(SafetyPolicy::is_blocked_app(Some("1Password.exe"), &safety));
        assert!(SafetyPolicy::is_blocked_app(
            Some("C:\\Program Files\\Bitwarden\\bitwarden.exe"),
            &safety
        ));
        assert!(SafetyPolicy::is_blocked_app(Some("KeePassXC.exe"), &safety));
        assert!(SafetyPolicy::is_blocked_app(
            Some("WindowsSecurity.exe"),
            &safety
        ));
        assert!(!SafetyPolicy::is_blocked_app(Some("msedge.exe"), &safety));
    }

    #[test]
    fn app_state_reconciles_legacy_config_models_stt_and_r1_share_screen() {
        let legacy_json = r#"{
          "autonomyMode": "auto",
          "general": {
            "sttModel": "gemini:gemini-transcribe-1"
          },
          "providers": {
            "groq": {
              "apiKey": "",
              "model": "openai/gpt-oss-20b"
            }
          },
          "safetyPrivacy": {
            "blockedApps": ["1Password.exe", "Bitwarden.exe"],
            "uiaFirstZeroScreenshot": true
          }
        }"#;
        let cfg: WinDiveConfig = serde_json::from_str(legacy_json).unwrap();
        let mem = Arc::new(MemoryStore::open_in_memory().unwrap());
        let state = AppState::from_parts(cfg, mem);

        assert_eq!(*state.active_provider.lock().unwrap(), ProviderKind::Groq);
        assert_eq!(
            *state.active_model.lock().unwrap(),
            ProviderKind::Groq.default_model()
        );
        assert_eq!(*state.stt_mode.lock().unwrap(), SttMode::Auto);
        assert_eq!(*state.stt_model.lock().unwrap(), "whisper-large-v3-turbo");
        assert!(*state.share_screen.lock().unwrap());
        assert!(state
            .config
            .lock()
            .unwrap()
            .effective_share_screen(false));
    }

    #[test]
    fn resolve_action_and_annotation_avoid_double_mapping_when_no_screenshot_captured() {
        let raw_click = DesktopAction::Click {
            x: -1200,
            y: -240,
            button: Some("left".into()),
            double_click: Some(false),
        };
        let raw_ann = ScreenAnnotation {
            kind: "targetRing".into(),
            x: -1200,
            y: -240,
            width: Some(64),
            height: Some(64),
            to_x: Some(-800),
            to_y: Some(-100),
            label: Some("Left Monitor".into()),
            color_hex: None,
        };

        // When captured is None (share_screen == false), raw physical negative-origin coordinates must stay untouched.
        assert_eq!(resolve_action_for_screen(&raw_click, None), raw_click);
        assert_eq!(resolve_annotation_for_screen(&raw_ann, None), raw_ann);

        // When captured is Some, image-space coordinates map onto the negative-origin virtual desktop.
        let cap = CapturedScreen {
            base64_png: String::new(),
            screen_x: -1920,
            screen_y: 0,
            width: 3840,
            height: 1080,
            image_width: 1920,
            image_height: 540,
        };
        let img_click = DesktopAction::Click {
            x: 0,
            y: 270,
            button: Some("left".into()),
            double_click: None,
        };
        assert_eq!(
            resolve_action_for_screen(&img_click, Some(&cap)),
            DesktopAction::Click {
                x: -1920,
                y: 540,
                button: Some("left".into()),
                double_click: None,
            }
        );
    }

    #[tokio::test]
    async fn wait_for_cancel_observes_flag_set_without_lost_wakeup() {
        let flag = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());

        let f_clone = Arc::clone(&flag);
        let n_clone = Arc::clone(&notify);
        let waiter = tokio::spawn(async move {
            wait_for_cancel(&f_clone, &n_clone).await;
        });

        tokio::task::yield_now().await;
        flag.store(true, Ordering::SeqCst);
        notify.notify_waiters();

        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("wait_for_cancel must wake promptly")
            .unwrap();
    }
}
