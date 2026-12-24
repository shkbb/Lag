//! The sound devices of the PC, and when they change.
#[cfg(target_os = "linux")]
#[path = "devices/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "devices/windows.rs"]
mod os;
pub use os::*;

#[derive(Debug, Clone)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_capture: bool,
}
