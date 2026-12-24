//! `screenshot.rs` on Linux: the desktop takes the picture (its Screenshot portal). The first time it may ask.
use lag_capture::linux::{
    portal::{Options, Portal, Refusal},
    x11,
};
use std::path::PathBuf;
use zbus::zvariant::Value;

/// `_device`: the desktop does not tell programs which monitor is which, its picture shows all of them.
pub(super) fn capture(_device: Option<String>) -> Result<image::RgbaImage, String> {
    // KDE writes its copy into the pictures folder, and on a system without one only says "no"; the folder goes after
    // the copy
    let _folder = Borrowed::new(lag_core::hardware::pictures());
    let uri = match ask() {
        // no portal for it on this desktop
        Err(Refusal::Failed(e)) if x11::is_session() => {
            log::info!("[Screenshot] {e}: asking the X server instead.");
            let (width, height, pixels) = x11::picture()?;
            return image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| "no picture".into());
        }
        asked => asked.map_err(|e| e.to_string())?,
    };
    let file = crate::system::from_uri(&uri).ok_or("no picture")?;
    let image = image::open(&file).map_err(|e| e.to_string());
    // the desktop's own copy (in the pictures folder): the user finds one screenshot, in Lag's library
    let _ = std::fs::remove_file(&file);
    Ok(image?.to_rgba8())
}
fn ask() -> Result<String, Refusal> {
    let portal = Portal::open("org.freedesktop.portal.Screenshot", |_| {})?;
    let options = Options::from([("interactive", Value::from(false)), ("modal", Value::from(false))]);
    let answer = portal.request("Screenshot", options, &|| true, |o| ("", o))?;
    let uri = answer.get("uri").and_then(|v| v.downcast_ref::<String>().ok());
    uri.ok_or_else(|| Refusal::Failed("the desktop gave no picture".into()))
}

/// A folder that is there for the time being: one that was not there goes again, unless somebody put something in.
struct Borrowed(Option<PathBuf>);
impl Borrowed {
    fn new(folder: Option<PathBuf>) -> Self {
        Self(folder.filter(|f| !f.exists() && std::fs::create_dir_all(f).is_ok()))
    }
}
impl Drop for Borrowed {
    fn drop(&mut self) {
        if let Some(folder) = &self.0 {
            let _ = std::fs::remove_dir(folder);
        }
    }
}

#[test]
fn a_missing_folder_is_only_borrowed() {
    let folder = std::env::temp_dir().join(format!("lag-borrowed-{}", std::process::id()));
    let borrowed = Borrowed::new(Some(folder.clone()));
    assert!(folder.is_dir());
    drop(borrowed);
    assert!(!folder.exists());
    std::fs::create_dir(&folder).unwrap();
    drop(Borrowed::new(Some(folder.clone())));
    assert!(folder.is_dir(), "the user's own folder stays");
    std::fs::remove_dir(&folder).unwrap();
}
