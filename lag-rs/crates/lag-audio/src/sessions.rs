//! Which programs play sound, and which process is which.
#[cfg(target_os = "linux")]
#[path = "sessions/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "sessions/windows.rs"]
mod os;
pub use os::*;

#[derive(Debug, Clone)]
pub struct AudioApp {
    pub exe_name: String,
    pub display_name: String,
    pub icon_png: Option<Vec<u8>>,
}
