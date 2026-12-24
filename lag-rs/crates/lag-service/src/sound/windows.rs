//! `sound.rs` on Windows.
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    core::PCWSTR,
    Win32::Media::Audio::{PlaySoundW, SND_FILENAME, SND_MEMORY, SND_NODEFAULT, SND_SYNC},
};

/// Returns when it has been heard. `file` when it is there, else `embedded`.
pub(super) fn play(file: &Path, embedded: &[u8]) -> Result<(), String> {
    let wide: Vec<_> = file.as_os_str().encode_wide().chain(Some(0)).collect();
    let (source, flags) = if file.is_file() {
        (PCWSTR(wide.as_ptr()), SND_FILENAME)
    } else {
        (PCWSTR(embedded.as_ptr().cast()), SND_MEMORY)
    };
    // synchronously, so the buffer and the path live through the complete sound
    if unsafe { PlaySoundW(source, None, flags | SND_NODEFAULT | SND_SYNC) }.as_bool() {
        Ok(())
    } else {
        Err("PlaySound failed".into())
    }
}
