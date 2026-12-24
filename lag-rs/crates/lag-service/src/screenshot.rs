//! Mirrors Services/ScreenshotService.cs: the screen as Screenshot_yyyy-MM-dd_HH-mm-ss.png in the library.
use std::path::PathBuf;

#[cfg(windows)]
#[path = "screenshot/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "screenshot/linux.rs"]
mod os;

pub fn capture(device: Option<String>, output_dir: String) -> Option<PathBuf> {
    match os::capture(device).and_then(|image| save(&image, output_dir.into())) {
        Ok(path) => {
            crate::stats::screenshot_saved();
            Some(path)
        }
        Err(e) => {
            log::warn!("[Screenshot] capture failed: {e}");
            None
        }
    }
}
fn save(image: &image::RgbaImage, folder: PathBuf) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let path = folder.join(chrono::Local::now().format("Screenshot_%Y-%m-%d_%H-%M-%S.png").to_string());
    image.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(path)
}
