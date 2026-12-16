pub mod apps;
pub mod audio;
pub mod capture;
pub mod input;
pub mod mouse_monitor;
pub mod permissions;
pub mod secrets;
pub mod uia;
pub mod window_ctx;

pub use apps::InstalledApps;
pub use audio::MicRecorder;
pub use capture::{probe_capture_capability, CaptureFrame, CapturedScreen, ScreenCapture};
pub use input::{minimum_jerk, to_virtualdesk_absolute, HeldInputGuard, InputController};
pub use mouse_monitor::{
    clear_global_user_override, global_mouse_snapshot, is_global_user_override_active,
    is_hook_running, record_global_synthetic_move, set_global_ai_controlling, MouseMonitor,
    WINDIVE_SYNTHETIC_EXTRA_INFO,
};
pub use permissions::{
    inspect_permissions, open_settings_uri, spawn_elevated_self, WindowsPermissions,
};
pub use secrets::SecretStore;
pub use uia::{invoke_element_at, UiAutomationReader, UiTreeSnapshot};
pub use window_ctx::{
    focus_window, virtual_screen_bounds, ForegroundWindowInfo, WindowCandidate, WindowContext,
};
