//! The frame of the main window: Lag draws its own title bar, so moving, resizing, corners, the icon and the first
//! show in the tray are asked of the system here. `frame/windows.rs`, `frame/linux.rs`.
#[cfg(windows)]
#[path = "frame/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "frame/linux.rs"]
mod os;
#[cfg(target_os = "linux")]
pub(crate) use os::on_event;
pub(crate) use os::{bring_to_front, first_show, install, move_with_pointer, set_chrome, set_icon, start_hidden};
