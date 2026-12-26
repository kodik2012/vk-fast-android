//! Native file dialogs used by cover/upload/download/local-music actions.
//!
//! Desktop builds call `rfd` directly. Android has no `rfd` backend, so the
//! dialogs report "canceled" and the actions stay hidden/unavailable there
//! instead of blocking the UI thread.

use std::path::PathBuf;

#[cfg(not(target_os = "android"))]
pub fn pick_file(title: &str, filter_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(title)
        .add_filter(filter_name, extensions)
        .pick_file()
}

#[cfg(target_os = "android")]
pub fn pick_file(_title: &str, _filter_name: &str, _extensions: &[&str]) -> Option<PathBuf> {
    None
}

#[cfg(not(target_os = "android"))]
pub fn save_file(
    title: &str,
    file_name: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(title)
        .set_file_name(file_name)
        .add_filter(filter_name, extensions)
        .save_file()
}

#[cfg(target_os = "android")]
pub fn save_file(
    _title: &str,
    _file_name: &str,
    _filter_name: &str,
    _extensions: &[&str],
) -> Option<PathBuf> {
    None
}

#[cfg(not(target_os = "android"))]
pub fn pick_folder(title: &str, start: PathBuf) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(title)
        .set_directory(start)
        .pick_folder()
}

#[cfg(target_os = "android")]
pub fn pick_folder(_title: &str, _start: PathBuf) -> Option<PathBuf> {
    None
}
