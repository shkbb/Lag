//! `gpucheck.rs` on Linux: run it in a compositor of its own (tools/linux-window.sh), never on somebody's desktop.
use std::process::{Command, Stdio};

/// Where the UI thread is when it stalls is only measured on Windows.
pub(super) struct Probe;
pub(super) fn start() -> Option<Probe> {
    None
}
pub(super) fn report(_: &Probe, _dir: &str) {}
pub(super) fn profile(_on: bool) {}
pub(super) fn probe_hook(_when: &str) {}

/// The editor draws into the window itself.
pub(super) fn editor_overlay() -> Option<crate::EditorOverlayWindow> {
    None
}
pub(super) fn send_key(_key: &str, _mode: &str) -> Result<String, String> {
    Err("Lag never presses keys here".into())
}
/// The whole desktop into a PNG, by KDE's own tool.
pub(super) fn screen(_window: &slint::Window, path: &str) -> Option<(u32, u32)> {
    let shot = Command::new("spectacle").args(["-b", "-n", "-f", "-o", path]).stderr(Stdio::null()).status().ok()?;
    shot.success().then(|| image::image_dimensions(path).ok())?
}
