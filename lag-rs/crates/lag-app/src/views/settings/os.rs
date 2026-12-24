//! Folder and file pickers, the diagnostics zip.

use super::*;
use std::path::Path;

pub(super) fn browse_folder(current: &str) -> Option<String> {
    crate::system::ask_for_folder(&tr("Browse_Title"), current)
}
/// System Open (`save` = None) or Save As (`save` = Some(default file name)) dialog for one theme file: `.lag`
/// (saving), `.lag` or a `.lagtheme` made before 2.2 (opening). None = cancelled.
pub(super) fn pick_theme_file(save: Option<&str>) -> Option<String> {
    let pattern = if save.is_some() { "*.lag" } else { "*.lag;*.lagtheme" };
    pick_file(save, &tr("Theme_FileFilter"), pattern, "lag")
}

/// System Open / Save As dialog for one file of the kind `pattern` (`*.png;*.jpg`), named `filter` in the list;
/// `ext` is added to a saved name without one. None = cancelled. Blocks: call it off the UI thread.
pub(crate) fn pick_file(save: Option<&str>, filter: &str, pattern: &str, ext: &str) -> Option<String> {
    crate::system::ask_for_file(&crate::system::FileQuestion {
        title: None,
        kind: filter,
        patterns: pattern,
        save_as: save,
        extension: ext,
        owner: 0,
    })
}

/// Minimal ZIP STORE writer: avoids staging/copying logs and streams each file only once.
/// Records UTF-8 names and CRC32; no new compression dependency is needed by this package.
pub(super) fn diagnostics_zip(directory: &Path, destination: &Path) -> std::io::Result<()> {
    use std::io::{Read, Seek, Write};
    fn u16le(w: &mut impl Write, n: u16) -> std::io::Result<()> {
        w.write_all(&n.to_le_bytes())
    }
    fn u32le(w: &mut impl Write, n: u32) -> std::io::Result<()> {
        w.write_all(&n.to_le_bytes())
    }
    let mut zip = std::fs::File::create(destination)?;
    let mut central = Vec::new();
    let mut count = 0u16;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned().into_bytes();
        let name_len = u16::try_from(name.len()).map_err(|_| std::io::Error::other("diagnostic filename too long"))?;
        let offset = u32::try_from(zip.stream_position()?)
            .map_err(|_| std::io::Error::other("diagnostics exceed ZIP32 size"))?;
        let mut input = std::fs::File::open(entry.path())?;
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes)?;
        let size = u32::try_from(bytes.len()).map_err(|_| std::io::Error::other("log exceeds ZIP32 size"))?;
        let mut crc = !0u32;
        for b in &bytes {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320u32.wrapping_mul(crc & 1));
            }
        }
        crc = !crc;
        u32le(&mut zip, 0x04034b50)?;
        for v in [20, 0x800, 0, 0, 0x21] {
            u16le(&mut zip, v)?;
        }
        u32le(&mut zip, crc)?;
        u32le(&mut zip, size)?;
        u32le(&mut zip, size)?;
        u16le(&mut zip, name_len)?;
        u16le(&mut zip, 0)?;
        zip.write_all(&name)?;
        zip.write_all(&bytes)?;
        u32le(&mut central, 0x02014b50)?;
        for v in [20, 20, 0x800, 0, 0, 0x21] {
            u16le(&mut central, v)?;
        }
        u32le(&mut central, crc)?;
        u32le(&mut central, size)?;
        u32le(&mut central, size)?;
        for v in [name_len, 0, 0, 0, 0] {
            u16le(&mut central, v)?;
        }
        u32le(&mut central, 0)?;
        u32le(&mut central, offset)?;
        central.write_all(&name)?;
        count = count.checked_add(1).ok_or_else(|| std::io::Error::other("too many diagnostic files"))?;
    }
    let offset =
        u32::try_from(zip.stream_position()?).map_err(|_| std::io::Error::other("diagnostics exceed ZIP32 size"))?;
    zip.write_all(&central)?;
    u32le(&mut zip, 0x06054b50)?;
    u16le(&mut zip, 0)?;
    u16le(&mut zip, 0)?;
    u16le(&mut zip, count)?;
    u16le(&mut zip, count)?;
    u32le(&mut zip, central.len() as u32)?;
    u32le(&mut zip, offset)?;
    u16le(&mut zip, 0)?;
    zip.flush()
}
pub(super) fn export_diagnostics() -> std::io::Result<()> {
    let logs =
        lag_core::filelog::log_directory().ok_or_else(|| std::io::Error::other("Documents directory unavailable"))?;
    let parent = logs.parent().ok_or_else(|| std::io::Error::other("Invalid logs path"))?;
    std::fs::create_dir_all(&logs)?;
    let target = parent.join(format!("Lag-diagnostics-{}.zip", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")));
    diagnostics_zip(&logs, &target)?;
    crate::system::show_in_folder(&target);
    Ok(())
}
