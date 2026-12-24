use super::{as_root, epic_install_location, normalize};
use std::collections::HashSet;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::System::Registry::*;

pub(super) fn read_windows_game_list() -> HashSet<String> {
    reg_subkey_values(HKEY_CURRENT_USER, r"System\GameConfigStore\Children", "MatchedExeFullPath")
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| normalize(&p))
        .collect()
}

pub(super) fn read_launcher_roots() -> Vec<String> {
    let mut roots = Vec::new();
    // Epic: one manifest per installed game
    if let Some(data) = std::env::var_os("ProgramData") {
        let dir = std::path::Path::new(&data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                if e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
                    if let Some(loc) = std::fs::read_to_string(e.path()).ok().as_deref().and_then(epic_install_location)
                    {
                        roots.extend(as_root(&loc));
                    }
                }
            }
        }
    }
    // GOG and Ubisoft keep install folders in the registry
    for (key, value) in [
        (r"SOFTWARE\WOW6432Node\GOG.com\Games", "path"),
        (r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs", "InstallDir"),
    ] {
        roots.extend(reg_subkey_values(HKEY_LOCAL_MACHINE, key, value).iter().filter_map(|p| as_root(p)));
    }
    roots
}

/// The string `value` of every direct subkey of `root\path` (missing keys / values are skipped).
fn reg_subkey_values(root: HKEY, path: &str, value: &str) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from(path), Some(0), KEY_READ, &mut key).is_err() {
            return out;
        }
        let value = HSTRING::from(value);
        for index in 0.. {
            let mut name = [0u16; 512];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None).is_err() {
                break;
            }
            let sub = PCWSTR(name.as_ptr());
            let mut size = 0u32;
            if RegGetValueW(key, sub, &value, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_err() || size < 2 {
                continue;
            }
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            if RegGetValueW(key, sub, &value, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
                .is_ok()
            {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                out.push(String::from_utf16_lossy(&buf[..end]));
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}
