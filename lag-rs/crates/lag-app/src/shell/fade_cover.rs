//! Black over everything while the player switches to fullscreen and back (owner, 2026-11-16: "fade everything to
//! black and back, like other players, so the window rescale is never visible").
#[cfg(windows)]
#[path = "fade_cover/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "fade_cover/linux.rs"]
mod os;
pub use os::*;
