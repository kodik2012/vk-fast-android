//! Desktop entry point. The application itself lives in the library crate so
//! the Android build can reuse it from `android/entry` (`libmain.so`).

fn main() -> eframe::Result {
    vk_fast::desktop_main()
}
