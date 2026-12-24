//! `sound.rs` on Linux.
use std::path::Path;

/// Returns when it has been heard. `file` when it is there, else `embedded`.
pub(super) fn play(file: &Path, embedded: &[u8]) -> Result<(), String> {
    let own = std::fs::read(file).ok();
    lag_audio::play_wav(own.as_deref().unwrap_or(embedded)).map_err(|e| e.to_string())
}
