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
    objects::{JObject, JValue},
};
use winit::platform::android::activity::AndroidApp;

static VM: AtomicUsize = AtomicUsize::new(0);
static ACTIVITY: AtomicUsize = AtomicUsize::new(0);
static INSETS_FAILED: AtomicBool = AtomicBool::new(false);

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
            let bottom = env.get_field(&values, field("bottom"), jni_sig!("I"))?.i()?;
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
        Ok([left, top, right, bottom]) => {
            [left as f32, top as f32, right as f32, bottom as f32]
        }
        Err(error) => {
            if !INSETS_FAILED.swap(true, Ordering::Relaxed) {
                eprintln!("VK Fast: system bar insets are unavailable: {error:?}");
            }
            [0.0; 4]
        }
    }
}

/// Called by `android-activity` on its NativeActivity main-loop thread.
#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
    VM.store(app.vm_as_ptr() as usize, Ordering::Release);
    ACTIVITY.store(app.activity_as_ptr() as usize, Ordering::Release);
    vk_fast::set_android_safe_area_provider(safe_area_insets_px);
    vk_fast::android_run(app);
}
