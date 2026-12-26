//! Android process setup: writable directories and startup diagnostics.
//!
//! The NativeActivity owns the app sandbox; everything else in the app keeps
//! using `storage::app_paths`. Nothing here touches desktop integrations
//! (tray, MPRIS/SMTC, Discord RPC, global hotkeys, single-instance IPC).

use std::sync::OnceLock;

/// Set by `android/entry` before `android_run`: reads the status bar, cutout,
/// navigation bar and keyboard insets in physical pixels
/// (`[left, top, right, bottom]`). It lives in the `cdylib` crate because
/// only that crate may call JNI.
static SAFE_AREA_PROVIDER: OnceLock<fn() -> [f32; 4]> = OnceLock::new();

pub fn set_safe_area_provider(provider: fn() -> [f32; 4]) {
    let _ = SAFE_AREA_PROVIDER.set(provider);
}

pub fn safe_area_insets_px() -> [f32; 4] {
    SAFE_AREA_PROVIDER
        .get()
        .copied()
        .map_or([0.0; 4], |provider| provider())
}

/// Paths are taken from the Activity before any app state opens. The files
/// directory is private to the app and survives updates.
pub fn init(app: &winit::platform::android::activity::AndroidApp) {
    let Some(files) = app.internal_data_path() else {
        return;
    };
    if let Err(error) = std::fs::create_dir_all(&files) {
        eprintln!("VK Fast: app data directory is unavailable: {error}");
        return;
    }
    let cache = files.join("cache");
    crate::storage::app_paths::set_android_dirs(files, cache);
}

/// Keeps a startup failure visible on a device where stderr is discarded.
pub fn record_start_error(error: &eframe::Error) {
    let message = format!("VK Fast failed to start: {error}\n");
    eprintln!("{message}");
    if let Ok(cache) = crate::storage::app_paths::cache_dir()
        && std::fs::create_dir_all(&cache).is_ok()
    {
        let _ = std::fs::write(cache.join("start-error.txt"), message);
    }
}
