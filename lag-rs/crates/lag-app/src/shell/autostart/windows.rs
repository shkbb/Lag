//! The registry's Run key and the Game Bar's switches.
use windows::{
    core::{w, PCWSTR},
    Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
};

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
pub(super) fn start_with_system(enable: bool) -> Result<(), String> {
    write_run_key(enable).map_err(|e| e.to_string())
}
fn write_run_key(enable: bool) -> windows::core::Result<()> {
    unsafe {
        let mut key = HKEY::default();
        let result = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            None,
            KEY_SET_VALUE,
            &mut key,
        );
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        result.ok()?;
        let key = Key(key);
        if enable {
            if let Ok(exe) = std::env::current_exe() {
                let text = format!("\"{}\"", exe.display());
                let data: Vec<u8> = text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
                RegSetValueExW(key.0, w!("Lag"), None, REG_SZ, Some(&data)).ok()?;
            }
        } else {
            let status = RegDeleteValueW(key.0, w!("Lag"));
            if status != ERROR_FILE_NOT_FOUND {
                status.ok()?;
            }
        }
    }
    Ok(())
}
pub(super) fn disable_game_mode(disable: bool) -> Result<(), String> {
    write_game_mode(disable).map_err(|e| e.to_string())
}
fn write_game_mode(disable: bool) -> windows::core::Result<()> {
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\GameBar"),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let key = Key(key);
        let data = u32::from(!disable).to_le_bytes();
        for name in [w!("AllowAutoGameMode"), w!("AutoGameModeEnabled")] {
            RegSetValueExW(key.0, name, None, REG_DWORD, Some(&data)).ok()?;
        }
    }
    Ok(())
}
