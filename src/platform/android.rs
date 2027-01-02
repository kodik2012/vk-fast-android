//! Android process setup: writable directories and startup diagnostics.
//!
//! The NativeActivity owns the app sandbox; everything else in the app keeps
//! using `storage::app_paths`. Nothing here touches desktop integrations
//! (tray, MPRIS/SMTC, Discord RPC, global hotkeys, single-instance IPC).

use std::{
    sync::{Mutex, OnceLock, mpsc::SyncSender},
    time::Duration,
};

use crate::{
    platform::system_media::{Command, Status},
    ui::repaint_target::RepaintTarget,
};

/// Set by `android/entry` before `android_run`: reads the status bar, cutout,
/// navigation bar and keyboard insets in physical pixels
/// (`[left, top, right, bottom]`). It lives in the `cdylib` crate because
/// only that crate may call JNI.
static SAFE_AREA_PROVIDER: OnceLock<fn() -> [f32; 4]> = OnceLock::new();

/// Pushes a media snapshot to the Java foreground service
/// (`title, artist, album, cover_url, duration_ms, status, position_ms`,
/// status: 0 stopped, 1 paused, 2 playing). Implemented in `android/entry`
/// with JNI calls; the application crate itself stays free of `unsafe`.
type MediaPublisher = fn(&str, &str, &str, Option<&str>, i64, i32, i64);
static MEDIA_PUBLISHER: OnceLock<MediaPublisher> = OnceLock::new();

/// Opens an https link through the Activity (`Intent.ACTION_VIEW`).
/// Implemented in `android/entry` with JNI; the application crate stays
/// free of `unsafe`.
type UrlOpener = fn(&str) -> bool;
static URL_OPENER: OnceLock<UrlOpener> = OnceLock::new();

pub fn set_url_opener(opener: UrlOpener) {
    let _ = URL_OPENER.set(opener);
}

pub fn open_url(url: &str) -> bool {
    URL_OPENER.get().is_some_and(|opener| opener(url))
}

/// Saves a finished download into the shared Music collection
/// (`Music/VK Fast` through MediaStore on Android 10+). Implemented in
/// `android/entry` with JNI; returns the saved location for the UI.
type AudioSaver = fn(&str, &str, &str) -> Option<String>;
static AUDIO_SAVER: OnceLock<AudioSaver> = OnceLock::new();

pub fn set_audio_saver(saver: AudioSaver) {
    let _ = AUDIO_SAVER.set(saver);
}

pub fn save_audio(source_path: &str, display_name: &str, mime_type: &str) -> Option<String> {
    AUDIO_SAVER
        .get()
        .and_then(|saver| saver(source_path, display_name, mime_type))
}

/// Commands received from the Java `MediaSession`/notification are queued
/// here and wake egui; the resident application remains the only owner of
/// playback.
static MEDIA_SINK: Mutex<Option<(SyncSender<Command>, RepaintTarget)>> = Mutex::new(None);

pub fn set_media_publisher(publisher: MediaPublisher) {
    let _ = MEDIA_PUBLISHER.set(publisher);
}

pub fn set_media_sink(sender: SyncSender<Command>, repaint: RepaintTarget) {
    if let Ok(mut sink) = MEDIA_SINK.lock() {
        *sink = Some((sender, repaint));
    }
}

pub fn publish_media(
    title: &str,
    artist: &str,
    album: &str,
    cover_url: Option<&str>,
    duration_ms: i64,
    status: Status,
    position_ms: i64,
) {
    let Some(publisher) = MEDIA_PUBLISHER.get() else {
        return;
    };
    let status = match status {
        Status::Stopped => 0,
        Status::Paused => 1,
        Status::Playing => 2,
    };
    publisher(
        title,
        artist,
        album,
        cover_url,
        duration_ms.max(0),
        status,
        position_ms.max(0),
    );
}

/// Called from `android/entry`'s JNI callback (Java main thread or a binder
/// thread): 1 play, 2 pause, 3 toggle, 4 next, 5 previous, 6 stop,
/// 7 seek to `position_ms`.
pub fn deliver_media_command(code: i32, position_ms: i64) {
    let command = match code {
        1 => Command::Play,
        2 => Command::Pause,
        3 => Command::Toggle,
        4 => Command::Next,
        5 => Command::Previous,
        6 => Command::Stop,
        7 => Command::SetPosition {
            position: Duration::from_millis(position_ms.clamp(0, i64::from(u32::MAX)) as u64),
            track_id: None,
        },
        _ => return,
    };
    let Ok(mut sink) = MEDIA_SINK.lock() else {
        return;
    };
    if let Some((sender, repaint)) = sink.as_mut() {
        let _ = sender.try_send(command);
        repaint.request_repaint();
    }
}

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
