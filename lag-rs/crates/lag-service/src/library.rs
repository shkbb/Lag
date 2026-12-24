//! The folder with the clips: where it is, what in it is a clip, its size limit.
use lag_core::settings::SettingsData;
use std::path::{Path, PathBuf};

pub mod storage;

/// Video container extensions in exact C# pattern order (LibraryViewModel.cs:184).
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "avi", "gif"];
/// Screenshot extensions in exact C# pattern order (LibraryViewModel.cs:187).
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| extensions.iter().any(|p| ext.eq_ignore_ascii_case(p)))
}
pub fn is_image_file(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}
pub fn is_video_file(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

/// Deterministic disk thumbnail path: `%LocalAppData%\Lag\thumbnails\{UPPER_MD5(lower_utf8_path)}.jpg`.
pub fn thumbnail_cache_path(thumb_cache_dir: &Path, video_path: &str) -> PathBuf {
    thumb_cache_dir.join(format!("{}.jpg", lag_core::metadata::path_hash(video_path)))
}
pub fn default_thumbnail_cache_dir() -> Option<PathBuf> {
    lag_core::hardware::local_appdata().map(|p| p.join("Lag").join("thumbnails"))
}

pub fn resolve_library_dir(settings: &SettingsData) -> PathBuf {
    if let Some(p) = settings.library_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    crate::system::default_library()
}
