//! Operating-system integration: windows, tray, media keys, links and updates.

#[cfg(target_os = "android")]
pub(crate) mod android;

/// Opens an https link in the system browser (or the app handling its host).
/// On Android this goes through the Activity's `Intent.ACTION_VIEW`; the
/// desktop `open` crate has no Android backend.
pub(crate) fn open_external_url(url: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        android::open_url(url)
    }
    #[cfg(not(target_os = "android"))]
    {
        open::that(url).is_ok()
    }
}
pub(crate) mod discord_rpc;
pub(crate) mod file_dialog;
pub(crate) mod file_manager;
pub(crate) mod flatpak;
pub(crate) mod link_router;
pub(crate) mod single_instance;
pub(crate) mod system_media;
pub(crate) mod system_tray;
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) mod updater;
pub(crate) mod volume_keys;
pub(crate) mod window_focus;
pub(crate) mod window_shell;
pub(crate) mod window_state;
