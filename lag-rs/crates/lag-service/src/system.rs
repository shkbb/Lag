//! What Lag asks the system for besides its windows: one running Lag, folders and dialogs of the desktop, the
//! recycle bin, other processes. The same functions on both systems: `system/windows.rs`, `system/linux.rs`.
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

#[cfg(windows)]
#[path = "system/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "system/linux.rs"]
mod os;

pub use os::{
    acquire_single_instance, end_other, end_process, fatal_message, full_screen_in_front, open_folder, prepare,
    process_alive, raise_timer_resolution, recorded_at, safe_start, set_recorded_at, show_in_folder, splash_position,
    to_recycle_bin,
};

#[cfg(target_os = "linux")]
pub use os::{from_uri, runtime_dir, sandboxed, APP_ID};

/// Like `acquire_single_instance`, but with `wait` keeps trying for up to 10 s (a restart: the old Lag is still
/// shutting down).
pub fn acquire_single_instance_waiting(wait: bool) -> Option<os::SingleInstance> {
    for _ in 0..if wait { 50 } else { 1 } {
        if let Some(i) = acquire_single_instance() {
            return Some(i);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    None
}

/// A question to the user in the system's own Open / Save window.
pub struct FileQuestion<'a> {
    pub title: Option<&'a str>,
    /// The name of the kind of file ("Videos") and its patterns ("*.mp4;*.mkv").
    pub kind: &'a str,
    pub patterns: &'a str,
    /// Save under this name instead of opening a file.
    pub save_as: Option<&'a str>,
    /// Added to a saved name without one.
    pub extension: &'a str,
    /// Lag's window under the dialog (`shell::nofocus::handle`), 0 = none.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub owner: isize,
}
/// None = cancelled. Blocks until the user answers: call it off the UI thread.
pub fn ask_for_file(question: &FileQuestion) -> Option<String> {
    os::ask_for_file(question)
}
/// None = cancelled. Blocks until the user answers: call it off the UI thread.
pub fn ask_for_folder(title: &str, current: &str) -> Option<String> {
    os::ask_for_folder(title, current)
}

/// A helper program (FFmpeg) that never opens a window of its own.
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    os::make_quiet(&mut command, false);
    command
}
/// The same, below normal priority: a background never takes time from a game.
pub fn quiet_in_background(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    os::make_quiet(&mut command, true);
    command
}

/// Where clips go unless the user chose another folder.
pub fn default_library() -> PathBuf {
    lag_core::hardware::videos().unwrap_or_else(|| PathBuf::from(".")).join("Lag")
}

/// 100 ns since 1601 (Windows' file time), the number the library has always sorted and keyed by.
pub fn file_time(time: SystemTime) -> u64 {
    const EPOCH: i128 = 116_444_736_000_000_000;
    let since = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => (after.as_nanos() / 100) as i128,
        Err(before) => -((before.duration().as_nanos() / 100) as i128),
    };
    (EPOCH + since).max(0) as u64
}
/// When the file was last written, as `file_time`.
pub fn written_at(meta: &std::fs::Metadata) -> u64 {
    meta.modified().map_or(0, file_time)
}

/// Free and total bytes where `path` is, or will be once it is made.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let path = std::path::absolute(path).ok()?;
    let space = path.ancestors().find(|p| p.exists()).and_then(lag_cloud_drive::os::disk_space)?;
    Some((space.free, space.total.filter(|t| *t > 0)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_times_are_those_of_windows() {
        use std::time::Duration;
        assert_eq!(file_time(SystemTime::UNIX_EPOCH), 116_444_736_000_000_000);
        assert_eq!(file_time(SystemTime::UNIX_EPOCH + Duration::from_nanos(1_500)), 116_444_736_000_000_015);
        assert_eq!(file_time(SystemTime::UNIX_EPOCH - Duration::from_secs(1)), 116_444_735_990_000_000);
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let meta = std::fs::metadata(std::env::current_exe().unwrap()).unwrap();
            assert_eq!(written_at(&meta), meta.last_write_time());
            assert_eq!(file_time(recorded_at(&meta)), meta.creation_time());
        }
    }
    #[test]
    fn the_date_of_a_clip_can_be_kept() {
        let file = std::env::temp_dir().join(format!("lag-date-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let day = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        set_recorded_at(&file, day).unwrap();
        assert_eq!(recorded_at(&std::fs::metadata(&file).unwrap()), day);
        std::fs::remove_file(&file).unwrap();
    }
    #[test]
    fn a_folder_that_is_not_there_yet_has_its_disk() {
        let (free, total) = disk_space(&std::env::temp_dir().join("lag-not-there").join("deeper")).unwrap();
        assert!(free <= total && total > 0);
    }
    #[test]
    fn this_process_lives_and_a_waited_one_does_not() {
        assert!(process_alive(std::process::id()));
        let mut child =
            quiet(std::env::current_exe().unwrap()).arg("--list").stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        drop(child);
        assert!(!process_alive(pid));
    }
}
