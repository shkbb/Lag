//! Lag's windows above a game: the notification, the statistics, the strip. They never take the keyboard from the
//! game unless asked to (`allow_focus` + `activate`). Call `apply_no_focus` right before a window is first shown and
//! again once it exists. The same functions on both systems: `nofocus/windows.rs`, `nofocus/linux.rs`.
#[cfg(windows)]
#[path = "nofocus/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "nofocus/linux.rs"]
mod os;
pub use os::*;
