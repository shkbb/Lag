//! Lag in the desktop's list of programs (freedesktop.org). Not only for the menu: a desktop gives hotkeys, an icon in
//! the taskbar and lasting permissions only to a program it knows by such an entry. A package brings its own; a
//! copy started from a folder, or an AppImage, writes one for the user.
use crate::system::APP_ID;
use std::{
    io,
    path::{Path, PathBuf},
};

/// The file that starts this Lag.
pub fn program() -> io::Result<PathBuf> {
    // the file the user keeps, not the folder it is mounted in while it runs
    std::env::var_os("APPIMAGE").map_or_else(std::env::current_exe, |image| Ok(image.into()))
}
/// `Lag --desktop-files <share folder> <program>`: the entry and the icons for a package (tools/package-linux.sh).
pub fn for_package() -> Option<io::Result<bool>> {
    let mut args = std::env::args_os().skip_while(|a| a != "--desktop-files").skip(1).map(PathBuf::from);
    Some(write(&args.next()?, &args.next()?))
}
/// Before the first window and the first question to the desktop.
pub fn install() {
    // the desktop finds the entry of a window by this name
    if let Err(e) = slint::BackendSelector::new().select().and_then(|()| slint::set_xdg_app_id(APP_ID)) {
        log::warn!("[Startup] {e}");
    }
    let shared = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let shared = if shared.is_empty() { "/usr/local/share:/usr/share" } else { &shared };
    let packaged = shared.split(':').any(|d| Path::new(d).join(file()).is_file());
    let Some(own) = lag_core::hardware::local_appdata().filter(|_| !packaged) else { return };
    match program().and_then(|exe| write(&own, &exe)) {
        Ok(true) => log::info!("[Startup] added to the desktop's list of programs."),
        Ok(false) => {}
        Err(e) => log::warn!("[Startup] not in the desktop's list of programs: {e}"),
    }
}
fn file() -> String {
    format!("applications/{APP_ID}.desktop")
}
/// Every size of the icon that Lag.exe has: small ones are drawn with thicker lines, no desktop can shrink that well.
fn icons() -> Vec<(String, Vec<u8>)> {
    let sizes =
        ico::IconDir::read(std::io::Cursor::new(include_bytes!("../../../../../InstantReplay/Assets/icon.ico")));
    let sizes = sizes.map(|all| all.entries().to_vec()).unwrap_or_default();
    let pngs = sizes.into_iter().filter(|e| e.is_png());
    pngs.map(|e| (format!("icons/hicolor/{0}x{0}/apps/{APP_ID}.png", e.width()), e.data().to_vec())).collect()
}
/// False: it was there already.
fn write(data: &Path, exe: &Path) -> io::Result<bool> {
    let mut changed = false;
    let text = entry(&exe.to_string_lossy()).into_bytes();
    for (name, content) in icons().into_iter().chain([(file(), text)]) {
        let path = data.join(name);
        if std::fs::read(&path).is_ok_and(|old| old == content) {
            continue;
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, content)?;
        changed = true;
    }
    Ok(changed)
}
/// Quoted as the Desktop Entry Specification asks: first for the command line, then for the file itself.
pub fn entry(exe: &str) -> String {
    let mut quoted = String::new();
    for c in exe.chars() {
        if ['"', '`', '$', '\\'].contains(&c) {
            quoted.push('\\');
        }
        quoted.push(c);
        if c == '%' {
            quoted.push('%');
        }
    }
    let quoted = quoted.replace('\\', "\\\\");
    format!("[Desktop Entry]\nType=Application\nName=Lag\nExec=\"{quoted}\"\nIcon={APP_ID}\nTerminal=false\nCategories=AudioVideo;Recorder;\nStartupWMClass={APP_ID}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn written_once_and_again_when_lag_moves() {
        let dir = std::env::temp_dir().join(format!("lag-entry-{}", std::process::id()));
        assert!(write(&dir, Path::new("/a/Lag")).unwrap());
        assert!(!write(&dir, Path::new("/a/Lag")).unwrap());
        assert!(write(&dir, Path::new("/b/Lag")).unwrap());
        assert!(std::fs::read_to_string(dir.join(file())).unwrap().contains("Exec=\"/b/Lag\""));
        for size in [16, 24, 32, 48, 64, 128, 256] {
            let icon = std::fs::read(dir.join(format!("icons/hicolor/{size}x{size}/apps/{APP_ID}.png"))).unwrap();
            assert!(icon.starts_with(b"\x89PNG"), "{size}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn odd_paths_are_quoted() {
        assert!(entry("/a$b/100%").contains("Exec=\"/a\\\\$b/100%%\"\n"), "{}", entry("/a$b/100%"));
    }
}
