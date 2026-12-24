//! An entry in the desktop's autostart folder (freedesktop.org), as every desktop's own settings write it.
use crate::{shell::desktop_entry::entry, system::APP_ID};
use lag_capture::linux::portal::{self, Options, Portal, Refusal};
use std::path::Path;
use zbus::zvariant::Value;

pub(super) fn start_with_system(enable: bool) -> Result<(), String> {
    if crate::system::sandboxed() {
        // the answer may be a question to the user first: not on the window's thread
        std::thread::spawn(move || {
            if let Err(e) = by_portal(enable) {
                log::warn!("[Startup] the desktop did not change the start with the system: {e}");
            }
        });
        return Ok(());
    }
    let folder = lag_core::hardware::config_dir().ok_or("no settings folder")?.join("autostart");
    let exe = crate::shell::desktop_entry::program().map_err(|e| e.to_string())?;
    write(&folder, &exe, enable).map_err(|e| e.to_string())
}
/// The autostart folder of the desktop is out of a sandbox's reach: the portal writes the entry.
fn by_portal(enable: bool) -> Result<(), Refusal> {
    let portal = Portal::open("org.freedesktop.portal.Background", |_| {})?;
    let options = Options::from([
        ("autostart", Value::from(enable)),
        ("commandline", Value::from(vec!["lag"])),
        ("reason", Value::from("Lag")),
    ]);
    let answer = portal.request("RequestBackground", options, &|| true, |o| (portal::parent(), o))?;
    let set = answer.get("autostart").and_then(|v| v.downcast_ref::<bool>().ok());
    (set == Some(enable)).then_some(()).ok_or(Refusal::Refused)
}
fn write(folder: &Path, exe: &Path, enable: bool) -> std::io::Result<()> {
    let file = folder.join(format!("{APP_ID}.desktop"));
    if enable {
        std::fs::create_dir_all(folder)?;
        return std::fs::write(file, entry(&exe.to_string_lossy()));
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
/// Windows only: there is no such mode here (the switch is not shown).
pub(super) fn disable_game_mode(_disable: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_entry_comes_and_goes() {
        let dir = std::env::temp_dir().join(format!("lag-autostart-{}", std::process::id()));
        write(&dir, Path::new("/opt/My Games/Lag"), true).unwrap();
        let text = std::fs::read_to_string(dir.join(format!("{APP_ID}.desktop"))).unwrap();
        assert!(text.contains("\nExec=\"/opt/My Games/Lag\"\n"), "{text}");
        for _ in 0..2 {
            write(&dir, Path::new("/opt/My Games/Lag"), false).unwrap();
        }
        assert!(!dir.join(format!("{APP_ID}.desktop")).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
