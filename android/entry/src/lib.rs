//! NativeActivity glue for VK Fast.
//!
//! Kept in its own crate so the application crate can keep
//! `unsafe_code = "forbid"`: `#[unsafe(no_mangle)]` and the JNI calls below are
//! the only unsafe items the Android port needs, and `android-activity`
//! requires the exported symbol in the loaded `cdylib`.
#![cfg(target_os = "android")]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use jni::{
    JavaVM, jni_sig, jni_str,
    objects::{JClass, JObject, JString, JValue},
};
use winit::platform::android::activity::AndroidApp;

static VM: AtomicUsize = AtomicUsize::new(0);
static ACTIVITY: AtomicUsize = AtomicUsize::new(0);
static INSETS_FAILED: AtomicBool = AtomicBool::new(false);
static MEDIA_FAILED: AtomicBool = AtomicBool::new(false);

const MEDIA_SERVICE_CLASS: &str = "io.github.eml3ss.vkfast.MediaPlaybackService";

/// System bar, cutout and keyboard insets in physical pixels
/// (`[left, top, right, bottom]`).
///
/// On Android 15/HyperOS the NativeActivity surface spans the whole screen,
/// so the app keeps its own content clear of the status bar and navigation
/// pill. Called from the UI thread for every frame; once the JVM thread is
/// attached each call is a few cheap JNI method calls.
fn safe_area_insets_px() -> [f32; 4] {
    let (vm, activity) = (VM.load(Ordering::Acquire), ACTIVITY.load(Ordering::Acquire));
    if vm == 0 || activity == 0 {
        return [0.0; 4];
    }
    // SAFETY: both pointers were stored from the live `AndroidApp` in
    // `android_main`; the JVM and Activity outlive the native thread loop.
    let vm = unsafe { JavaVM::from_raw(vm as *mut _) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<[i32; 4]> {
        // SAFETY: the Activity global reference stays valid while the native
        // thread runs, and this local reference does not escape the frame.
        let activity = unsafe { JObject::from_raw(env, activity as jni::sys::jobject) };
        let window = env
            .call_method(
                &activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        let insets = env
            .call_method(
                &decor,
                jni_str!("getRootWindowInsets"),
                jni_sig!("()Landroid/view/WindowInsets;"),
                &[],
            )?
            .l()?;
        let sdk = env
            .get_static_field(
                jni_str!("android/os/Build$VERSION"),
                jni_str!("SDK_INT"),
                jni_sig!("I"),
            )?
            .i()?;
        if sdk >= 30 {
            let kind = jni_str!("android/view/WindowInsets$Type");
            let mask = env
                .call_static_method(kind, jni_str!("systemBars"), jni_sig!("()I"), &[])?
                .i()?
                | env
                    .call_static_method(kind, jni_str!("displayCutout"), jni_sig!("()I"), &[])?
                    .i()?
                | env
                    .call_static_method(kind, jni_str!("ime"), jni_sig!("()I"), &[])?
                    .i()?;
            let values = env
                .call_method(
                    &insets,
                    jni_str!("getInsets"),
                    jni_sig!("(I)Landroid/graphics/Insets;"),
                    &[JValue::Int(mask)],
                )?
                .l()?;
            let field = |name: &str| jni::strings::JNIString::from(name);
            let left = env.get_field(&values, field("left"), jni_sig!("I"))?.i()?;
            let top = env.get_field(&values, field("top"), jni_sig!("I"))?.i()?;
            let right = env.get_field(&values, field("right"), jni_sig!("I"))?.i()?;
            let bottom = env
                .get_field(&values, field("bottom"), jni_sig!("I"))?
                .i()?;
            Ok([left, top, right, bottom])
        } else {
            let method = |name: &str| jni::strings::JNIString::from(name);
            let left = env
                .call_method(
                    &insets,
                    method("getSystemWindowInsetLeft"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let top = env
                .call_method(
                    &insets,
                    method("getSystemWindowInsetTop"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let right = env
                .call_method(
                    &insets,
                    method("getSystemWindowInsetRight"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let bottom = env
                .call_method(
                    &insets,
                    method("getSystemWindowInsetBottom"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            Ok([left, top, right, bottom])
        }
    });
    match result {
        Ok([left, top, right, bottom]) => [left as f32, top as f32, right as f32, bottom as f32],
        Err(error) => {
            if !INSETS_FAILED.swap(true, Ordering::Relaxed) {
                eprintln!("VK Fast: system bar insets are unavailable: {error:?}");
            }
            [0.0; 4]
        }
    }
}

/// Pushes the current media snapshot to the Java foreground service
/// (`MediaPlaybackService.publishState`). Called from the app's logic thread
/// roughly once a second while playing and on every state/track change.
fn media_publish(
    title: &str,
    artist: &str,
    album: &str,
    cover_url: Option<&str>,
    duration_ms: i64,
    status: i32,
    position_ms: i64,
) {
    let (vm, activity) = (VM.load(Ordering::Acquire), ACTIVITY.load(Ordering::Acquire));
    if vm == 0 || activity == 0 {
        return;
    }
    // SAFETY: both pointers were stored from the live `AndroidApp` in
    // `android_main`; the JVM and Activity outlive the native thread loop.
    let vm = unsafe { JavaVM::from_raw(vm as *mut _) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // SAFETY: the Activity global reference stays valid while the native
        // thread runs, and this local reference does not escape the frame.
        let activity = unsafe { JObject::from_raw(env, activity as jni::sys::jobject) };
        // The native thread is not attached by the Java class loader, so
        // resolve the service class through the Activity's own loader.
        let loader = env
            .call_method(
                &activity,
                jni_str!("getClassLoader"),
                jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let class_name: JObject = env.new_string(MEDIA_SERVICE_CLASS)?.into();
        let class_object = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&class_name)],
            )?
            .l()?;
        let class: JClass = env.cast_local::<JClass>(class_object)?;
        let title_object: JObject = env.new_string(title)?.into();
        let artist_object: JObject = env.new_string(artist)?.into();
        let album_object: JObject = env.new_string(album)?.into();
        let cover_object: JObject = env.new_string(cover_url.unwrap_or(""))?.into();
        let args = [
            JValue::Object(&activity),
            JValue::Int(status as jni::sys::jint),
            JValue::Object(&title_object),
            JValue::Object(&artist_object),
            JValue::Object(&album_object),
            JValue::Object(&cover_object),
            JValue::Long(duration_ms as jni::sys::jlong),
            JValue::Long(position_ms as jni::sys::jlong),
        ];
        let _ = env.call_static_method(
            &class,
            jni_str!("publishState"),
            jni_sig!(
                "(Landroid/content/Context;ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JJ)V"
            ),
            &args,
        )?;
        Ok(())
    });
    if let Err(error) = result
        && !MEDIA_FAILED.swap(true, Ordering::Relaxed)
    {
        eprintln!("VK Fast: media notification bridge is unavailable: {error:?}");
    }
}

/// Opens an https link through `VkFastActivity.openExternalUrl` (browser or
/// the VK app). The URL has already been checked by `qr_auth::valid_qr_url`.
fn open_external_url(url: &str) -> bool {
    let (vm, activity) = (VM.load(Ordering::Acquire), ACTIVITY.load(Ordering::Acquire));
    if vm == 0 || activity == 0 {
        return false;
    }
    // SAFETY: both pointers were stored from the live `AndroidApp`; the JVM
    // and Activity outlive the native thread loop.
    let vm = unsafe { JavaVM::from_raw(vm as *mut _) };
    match vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        // SAFETY: the Activity global reference stays valid while the native
        // thread runs, and this local reference does not escape the frame.
        let activity = unsafe { JObject::from_raw(env, activity as jni::sys::jobject) };
        let url_object: JObject = env.new_string(url)?.into();
        env.call_method(
            &activity,
            jni_str!("openExternalUrl"),
            jni_sig!("(Ljava/lang/String;)Z"),
            &[JValue::Object(&url_object)],
        )?
        .z()
    }) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("VK Fast: could not open external link: {error:?}");
            false
        }
    }
}

/// Saves a finished download through `VkFastActivity.saveAudioTrack`
/// (MediaStore "Music/VK Fast" on Android 10+, the app's own Music folder
/// before). Returns the saved location for the UI, or `None`.
fn save_audio_track(source_path: &str, display_name: &str, mime_type: &str) -> Option<String> {
    let (vm, activity) = (VM.load(Ordering::Acquire), ACTIVITY.load(Ordering::Acquire));
    if vm == 0 || activity == 0 {
        return None;
    }
    // SAFETY: both pointers were stored from the live `AndroidApp`; the JVM
    // and Activity outlive the native thread loop.
    let vm = unsafe { JavaVM::from_raw(vm as *mut _) };
    match vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
        // SAFETY: the Activity global reference stays valid while the native
        // thread runs, and this local reference does not escape the frame.
        let activity = unsafe { JObject::from_raw(env, activity as jni::sys::jobject) };
        let source: JObject = env.new_string(source_path)?.into();
        let name: JObject = env.new_string(display_name)?.into();
        let mime: JObject = env.new_string(mime_type)?.into();
        let saved = env
            .call_method(
                &activity,
                jni_str!("saveAudioTrack"),
                jni_sig!(
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
                ),
                &[
                    JValue::Object(&source),
                    JValue::Object(&name),
                    JValue::Object(&mime),
                ],
            )?
            .l()?;
        if saved.as_raw().is_null() {
            return Ok(None);
        }
        let saved = env.cast_local::<JString>(saved)?;
        Ok(Some(saved.try_to_string(env)?))
    }) {
        Ok(saved) => saved,
        Err(error) => {
            eprintln!("VK Fast: could not save the downloaded track: {error:?}");
            None
        }
    }
}

/// Called from `MediaPlaybackService.nativeOnMediaCommand` (Java main thread):
/// 1 play, 2 pause, 3 toggle, 4 next, 5 previous, 6 stop, 7 seek to ms.
///
/// # Safety
/// Called by the JVM with a valid `JNIEnv*` and `jclass`; neither is used.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_eml3ss_vkfast_MediaPlaybackService_nativeOnMediaCommand(
    _env: *mut std::ffi::c_void,
    _class: *mut std::ffi::c_void,
    code: jni::sys::jint,
    position_ms: jni::sys::jlong,
) {
    vk_fast::android_deliver_media_command(code, position_ms);
}

/// Called by `android-activity` on its NativeActivity main-loop thread.
#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
    VM.store(app.vm_as_ptr() as usize, Ordering::Release);
    ACTIVITY.store(app.activity_as_ptr() as usize, Ordering::Release);
    vk_fast::set_android_safe_area_provider(safe_area_insets_px);
    vk_fast::set_android_media_publisher(media_publish);
    vk_fast::set_android_url_opener(open_external_url);
    vk_fast::set_android_audio_saver(save_audio_track);
    vk_fast::android_run(app);
}
