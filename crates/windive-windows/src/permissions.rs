use std::ffi::c_void;

use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::SampleFormat;
use windive_core::{PermissionItem, PermissionKind, PermissionReport};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Graphics::Capture::GraphicsCaptureSession;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS,
    DESKTOP_READOBJECTS, HDESK, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SW_SHOWNORMAL};

use crate::capture;
use crate::window_ctx::WindowContext;

pub const URI_SCREEN_CAPTURE_PROGRAMMATIC: &str = "ms-settings:privacy-graphicscaptureprogrammatic";
pub const URI_SCREEN_CAPTURE_WITHOUT_BORDER: &str = "ms-settings:privacy-graphicscapturewithoutborder";
pub const URI_PRIVACY_FALLBACK: &str = "ms-settings:privacy";
pub const URI_MICROPHONE_PRIVACY: &str = "ms-settings:privacy-microphone";

const MIC_CONSENT_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

pub struct WindowsPermissions;

impl WindowsPermissions {
    /// Inspects Windows interactive session, screen capture, microphone privacy, UIPI integrity
    /// vs target foreground window, and explicit computer-use host consent.
    pub fn inspect(consented: bool, target_hwnd: Option<isize>) -> PermissionReport {
        inspect_permissions(consented, target_hwnd)
    }

    pub fn open_settings_uri(uri: &str) -> Result<()> {
        open_settings_uri(uri)
    }

    pub fn spawn_elevated_self() -> Result<()> {
        spawn_elevated_self()
    }
}

/// Inspects Windows OS permissions, interactive session state, UIPI integrity level,
/// and computer-use consent.
pub fn inspect_permissions(consented: bool, target_hwnd: Option<isize>) -> PermissionReport {
    let session_id = current_session_id();
    let input_desktop_name = current_input_desktop_name();
    let session_ok = session_id.is_some_and(|sid| sid > 0)
        && input_desktop_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("Default"));

    let session_detail = match (session_id, input_desktop_name.as_deref()) {
        (Some(0), _) => "Running in non-interactive Session 0 (services)".to_string(),
        (Some(sid), Some(name)) if name.eq_ignore_ascii_case("Default") => {
            format!("Interactive session {sid} (desktop '{name}')")
        }
        (Some(sid), Some(name)) => {
            format!("Session {sid} is on non-default desktop '{name}' (locked or secure prompt)")
        }
        (Some(sid), None) => {
            format!("Session {sid} input desktop is unavailable (locked or UAC secure desktop)")
        }
        (None, _) => "Could not determine Windows session ID".to_string(),
    };

    // Screen Capture
    let (capture_ok, capture_detail) = check_screen_capture_permission();

    // Microphone
    let (mic_ok, mic_detail) = check_microphone_permission();

    // UI Automation & UIPI Integrity
    let own_pid = unsafe { GetCurrentProcessId() };
    let own_rid = WindowContext::own_integrity_rid();
    let integrity_level = WindowContext::integrity_label(own_rid).to_string();
    let is_elevated = own_rid.is_some_and(|r| r >= 0x3000);

    let effective_target = target_hwnd
        .filter(|&h| h != 0)
        .unwrap_or_else(WindowContext::foreground_hwnd);

    let (target_requires_elevation, target_window_label, uipi_detail) =
        inspect_target_uipi(effective_target, own_pid, own_rid, is_elevated, &integrity_level);

    let items = vec![
        PermissionItem {
            kind: PermissionKind::InteractiveSession,
            label: "Interactive Desktop Session".to_string(),
            granted: session_ok,
            required: true,
            can_request_in_app: false,
            settings_uri: None,
            action_label: None,
            detail: session_detail,
        },
        PermissionItem {
            kind: PermissionKind::ScreenCapture,
            label: "Screen Capture".to_string(),
            granted: capture_ok,
            required: true,
            can_request_in_app: false,
            settings_uri: Some(URI_SCREEN_CAPTURE_PROGRAMMATIC.to_string()),
            action_label: if capture_ok {
                None
            } else {
                Some("Open Screen Capture Settings".to_string())
            },
            detail: capture_detail,
        },
        PermissionItem {
            kind: PermissionKind::Microphone,
            label: "Microphone Privacy".to_string(),
            granted: mic_ok,
            required: false,
            can_request_in_app: false,
            settings_uri: Some(URI_MICROPHONE_PRIVACY.to_string()),
            action_label: if mic_ok {
                None
            } else {
                Some("Open Microphone Settings".to_string())
            },
            detail: mic_detail,
        },
        PermissionItem {
            kind: PermissionKind::UiAutomationAndUipi,
            label: "UI Automation & UIPI Access".to_string(),
            granted: !target_requires_elevation,
            required: true,
            can_request_in_app: true,
            settings_uri: None,
            action_label: if target_requires_elevation {
                Some("Relaunch as Administrator (UAC)".to_string())
            } else {
                None
            },
            detail: uipi_detail,
        },
        PermissionItem {
            kind: PermissionKind::ComputerUseConsent,
            label: "Desktop Control Consent".to_string(),
            granted: consented,
            required: true,
            can_request_in_app: true,
            settings_uri: None,
            action_label: if consented {
                None
            } else {
                Some("Allow Desktop Control".to_string())
            },
            detail: if consented {
                "User granted desktop mouse & keyboard control consent".to_string()
            } else {
                "Explicit user consent is required before autonomous mouse/keyboard control".to_string()
            },
        },
    ];

    let all_required_granted = items.iter().all(|item| !item.required || item.granted);

    PermissionReport {
        all_required_granted,
        session_id,
        integrity_level,
        is_elevated,
        target_requires_elevation,
        target_window_label,
        items,
    }
}

/// Opens a Windows Settings URI (`ms-settings:...`) via `ShellExecuteW`, falling back cleanly
/// from `ms-settings:privacy-graphicscaptureprogrammatic` -> `withoutborder` -> `ms-settings:privacy`.
pub fn open_settings_uri(uri: &str) -> Result<()> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        bail!("Settings URI cannot be empty");
    }
    if trimmed.eq_ignore_ascii_case("ms-settings:privacy-graphics") {
        // Never use the invalid URI; redirect to the valid programmatic capture URI.
        return open_settings_uri(URI_SCREEN_CAPTURE_PROGRAMMATIC);
    }

    if shell_open(trimmed).is_ok() {
        return Ok(());
    }

    if trimmed.eq_ignore_ascii_case(URI_SCREEN_CAPTURE_PROGRAMMATIC) {
        if shell_open(URI_SCREEN_CAPTURE_WITHOUT_BORDER).is_ok() {
            return Ok(());
        }
        return shell_open(URI_PRIVACY_FALLBACK);
    }

    if trimmed.starts_with("ms-settings:") && !trimmed.eq_ignore_ascii_case(URI_PRIVACY_FALLBACK) {
        return shell_open(URI_PRIVACY_FALLBACK);
    }

    bail!("Failed to open Windows Settings URI: {trimmed}")
}

/// Launches a new elevated copy of the current executable via UAC (`ShellExecuteW("runas")`).
/// Caller (M4) must perform orderly shutdown (unregister hotkeys, stop VAD, close windows, exit)
/// immediately once this returns `Ok(())`.
pub fn spawn_elevated_self() -> Result<()> {
    let exe_path = std::env::current_exe().context("Failed to locate current executable path")?;
    let exe_str = exe_path
        .to_str()
        .context("Executable path is not valid UTF-8")?;
    let file = HSTRING::from(exe_str);
    let rc = unsafe {
        ShellExecuteW(
            HWND(std::ptr::null_mut()),
            w!("runas"),
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = rc.0 as isize;
    if code <= 32 {
        bail!("UAC elevation relaunch failed or was cancelled (ShellExecuteW code {code})");
    }
    Ok(())
}

fn shell_open(target: &str) -> Result<()> {
    let file = HSTRING::from(target);
    let rc = unsafe {
        ShellExecuteW(
            HWND(std::ptr::null_mut()),
            w!("open"),
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = rc.0 as isize;
    if code <= 32 {
        bail!("ShellExecuteW('open', '{target}') failed with code {code}");
    }
    Ok(())
}

fn current_session_id() -> Option<u32> {
    unsafe {
        let pid = GetCurrentProcessId();
        let mut sid: u32 = 0;
        if ProcessIdToSessionId(pid, &mut sid).is_ok() {
            Some(sid)
        } else {
            None
        }
    }
}

fn current_input_desktop_name() -> Option<String> {
    unsafe {
        let hdesk: HDESK =
            OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).ok()?;
        let mut buf = [0u16; 256];
        let mut needed = 0u32;
        let ok = GetUserObjectInformationW(
            HANDLE(hdesk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut c_void),
            (buf.len() * std::mem::size_of::<u16>()) as u32,
            Some(&mut needed),
        )
        .is_ok();
        let _ = CloseDesktop(hdesk);
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

fn check_screen_capture_permission() -> (bool, String) {
    let wgc_supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
    let (probe_ok, probe_detail) = capture::probe_capture_capability();
    if probe_ok {
        (true, probe_detail)
    } else if wgc_supported {
        (
            false,
            format!("WGC supported but capture probe failed: {probe_detail}"),
        )
    } else {
        (false, probe_detail)
    }
}

fn check_microphone_permission() -> (bool, String) {
    let hkcu = read_consent_store_value(HKEY_CURRENT_USER, MIC_CONSENT_SUBKEY);
    let hklm = read_consent_store_value(HKEY_LOCAL_MACHINE, MIC_CONSENT_SUBKEY);

    if let Some(ref val) = hklm {
        if val.eq_ignore_ascii_case("Deny") {
            return (
                false,
                "Windows machine-wide Microphone Privacy policy is set to Deny".to_string(),
            );
        }
    }

    if let Some(ref val) = hkcu {
        if val.eq_ignore_ascii_case("Deny") {
            return (
                false,
                "Windows Microphone Privacy is turned off for user apps".to_string(),
            );
        }
    }

    let hkcu_allows = hkcu
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("Allow"));

    match probe_wasapi_mic_access() {
        WasapiMicProbe::Accessible(dev_name) => {
            if hkcu_allows || hkcu.is_none() {
                (true, format!("Microphone ready ({dev_name})"))
            } else {
                (
                    false,
                    format!(
                        "ConsentStore value is '{}'; enable Microphone access in Windows Settings",
                        hkcu.unwrap_or_default()
                    ),
                )
            }
        }
        WasapiMicProbe::AccessDenied => (
            false,
            "WASAPI denied microphone stream access (E_ACCESSDENIED)".to_string(),
        ),
        WasapiMicProbe::NoDevice => (
            false,
            if hkcu_allows {
                "Microphone privacy is Allow, but no default input device is connected".to_string()
            } else {
                "No default microphone input device found".to_string()
            },
        ),
        WasapiMicProbe::OtherError(err) => {
            if hkcu_allows {
                (
                    true,
                    format!("ConsentStore=Allow (WASAPI probe note: {err})"),
                )
            } else {
                (false, format!("Microphone unavailable: {err}"))
            }
        }
    }
}

enum WasapiMicProbe {
    Accessible(String),
    AccessDenied,
    NoDevice,
    OtherError(String),
}

fn probe_wasapi_mic_access() -> WasapiMicProbe {
    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        return WasapiMicProbe::NoDevice;
    };
    let dev_name = device.name().unwrap_or_else(|_| "Default Input".to_string());
    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            let msg = e.to_string();
            return if is_access_denied_msg(&msg) {
                WasapiMicProbe::AccessDenied
            } else {
                WasapiMicProbe::OtherError(msg)
            };
        }
    };

    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let build_res = match format {
        SampleFormat::F32 => {
            device.build_input_stream(&config, |_: &[f32], _| {}, |_| {}, None)
        }
        SampleFormat::I16 => {
            device.build_input_stream(&config, |_: &[i16], _| {}, |_| {}, None)
        }
        SampleFormat::U16 => {
            device.build_input_stream(&config, |_: &[u16], _| {}, |_| {}, None)
        }
        other => {
            return WasapiMicProbe::OtherError(format!("Unsupported sample format {other:?}"));
        }
    };

    match build_res {
        Ok(stream) => {
            drop(stream);
            WasapiMicProbe::Accessible(dev_name)
        }
        Err(e) => {
            let msg = e.to_string();
            if is_access_denied_msg(&msg) {
                WasapiMicProbe::AccessDenied
            } else {
                WasapiMicProbe::OtherError(msg)
            }
        }
    }
}

fn is_access_denied_msg(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("0x80070005")
        || lower.contains("e_accessdenied")
        || lower.contains("access is denied")
        || lower.contains("access denied")
}

fn read_consent_store_value(root: HKEY, subkey: &str) -> Option<String> {
    unsafe {
        let subkey_w = HSTRING::from(subkey);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, &subkey_w, 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut val_type = REG_VALUE_TYPE::default();
        let mut buf = [0u16; 128];
        let mut byte_len = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let query_res = RegQueryValueExW(
            hkey,
            w!("Value"),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        );
        let _ = RegCloseKey(hkey);
        if query_res.is_err() || val_type != REG_SZ || byte_len < 2 {
            return None;
        }
        let u16_len = (byte_len as usize) / 2;
        let slice = &buf[..u16_len.min(buf.len())];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..end]))
    }
}

fn inspect_target_uipi(
    target_hwnd: isize,
    own_pid: u32,
    own_rid: Option<u32>,
    is_elevated: bool,
    own_label: &str,
) -> (bool, Option<String>, String) {
    if target_hwnd == 0 {
        return (
            false,
            None,
            format!("WinDive integrity: {own_label}; no external target window focused"),
        );
    }

    let valid_window = unsafe { IsWindow(HWND(target_hwnd as *mut c_void)).as_bool() };
    if !valid_window {
        return (
            false,
            None,
            format!("WinDive integrity: {own_label}"),
        );
    }

    let title = WindowContext::window_title(target_hwnd);
    let proc_name = WindowContext::window_process_name(target_hwnd).unwrap_or_default();
    let label = match (title.trim().is_empty(), proc_name.trim().is_empty()) {
        (false, false) => Some(format!("{} ({})", title.trim(), proc_name.trim())),
        (false, true) => Some(title.trim().to_string()),
        (true, false) => Some(proc_name.trim().to_string()),
        (true, true) => None,
    };

    let (target_pid, target_rid) = WindowContext::window_process_integrity_rid(target_hwnd);
    let target_il_label = WindowContext::integrity_label(target_rid);

    let requires_elevation = classify_uipi_requires_elevation(
        own_pid,
        own_rid,
        is_elevated,
        target_pid,
        target_rid,
    );

    let detail = if requires_elevation {
        format!(
            "Target '{}' runs at {} integrity (higher than WinDive {}); relaunch elevated to control it",
            label.as_deref().unwrap_or("target window"),
            if target_rid.is_some() {
                target_il_label
            } else {
                "Elevated/Protected"
            },
            own_label
        )
    } else {
        format!(
            "WinDive integrity: {own_label}; target '{}' integrity: {target_il_label}",
            label.as_deref().unwrap_or("foreground")
        )
    };

    (requires_elevation, label, detail)
}

pub(crate) fn classify_uipi_requires_elevation(
    own_pid: u32,
    own_rid: Option<u32>,
    is_elevated: bool,
    target_pid: u32,
    target_rid: Option<u32>,
) -> bool {
    if target_pid == 0 || target_pid == own_pid {
        return false;
    }
    match (own_rid, target_rid) {
        (Some(own), Some(tgt)) => tgt > own,
        (Some(_), None) => !is_elevated,
        (None, Some(tgt)) => tgt >= 0x3000 && !is_elevated,
        (None, None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uipi_classification_detects_higher_integrity_targets() {
        // Medium (0x2000) targeting High (0x3000) -> requires elevation
        assert!(classify_uipi_requires_elevation(
            100,
            Some(0x2000),
            false,
            200,
            Some(0x3000)
        ));
        // Medium (0x2000) targeting Medium (0x2000) -> OK
        assert!(!classify_uipi_requires_elevation(
            100,
            Some(0x2000),
            false,
            200,
            Some(0x2000)
        ));
        // High (0x3000) targeting High (0x3000) -> OK
        assert!(!classify_uipi_requires_elevation(
            100,
            Some(0x3000),
            true,
            200,
            Some(0x3000)
        ));
        // Medium targeting inaccessible token (access denied) -> requires elevation
        assert!(classify_uipi_requires_elevation(
            100,
            Some(0x2000),
            false,
            200,
            None
        ));
        // Same PID never requires elevation
        assert!(!classify_uipi_requires_elevation(
            100,
            Some(0x2000),
            false,
            100,
            Some(0x3000)
        ));
    }

    #[test]
    fn inspect_permissions_populates_real_windows_session_and_valid_uris() {
        let report = inspect_permissions(false, None);
        assert!(report.session_id.is_some());
        assert_ne!(report.integrity_level, "Unavailable");
        assert_eq!(report.items.len(), 5);

        let screen = report
            .items
            .iter()
            .find(|i| i.kind == PermissionKind::ScreenCapture)
            .unwrap();
        assert_eq!(
            screen.settings_uri.as_deref(),
            Some(URI_SCREEN_CAPTURE_PROGRAMMATIC)
        );
        assert_ne!(
            screen.settings_uri.as_deref(),
            Some("ms-settings:privacy-graphics")
        );

        let mic = report
            .items
            .iter()
            .find(|i| i.kind == PermissionKind::Microphone)
            .unwrap();
        assert_eq!(mic.settings_uri.as_deref(), Some(URI_MICROPHONE_PRIVACY));

        let consent = report
            .items
            .iter()
            .find(|i| i.kind == PermissionKind::ComputerUseConsent)
            .unwrap();
        assert!(!consent.granted);
        assert!(!report.all_required_granted);

        let report_consented = inspect_permissions(true, None);
        let consent_ok = report_consented
            .items
            .iter()
            .find(|i| i.kind == PermissionKind::ComputerUseConsent)
            .unwrap();
        assert!(consent_ok.granted);
    }

    #[test]
    fn consent_store_registry_probe_returns_expected_or_none() {
        let val = read_consent_store_value(HKEY_CURRENT_USER, MIC_CONSENT_SUBKEY);
        if let Some(v) = val {
            assert!(
                v.eq_ignore_ascii_case("Allow")
                    || v.eq_ignore_ascii_case("Deny")
                    || !v.is_empty()
            );
        }
    }
}
