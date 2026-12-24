//! `updater.rs` on Windows: WinHTTP, the installer's registry key, starting the installer.
use super::same_location;
use std::{path::Path, time::Duration};
use windows::{
    core::{w, PCWSTR},
    Win32::{Networking::WinHttp::*, System::Registry::*},
};

/// The installer's uninstall key (installer/Lag.iss AppId=Lag).
const UNINSTALL_KEY: &str = "Lag_is1";
fn uninstall_subkey() -> Vec<u16> {
    let key = std::env::var("LAG_UPDATE_KEY").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| UNINSTALL_KEY.into());
    format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{key}").encode_utf16().chain(Some(0)).collect()
}
/// The installer put Lag into `dir`.
pub(super) fn installed_in(dir: &Path) -> bool {
    let subkey_text = uninstall_subkey();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        // Read only, both per-user and per-machine Inno installations.
        let mut len = 0;
        unsafe {
            let subkey = PCWSTR(subkey_text.as_ptr());
            if RegGetValueW(root, subkey, w!("InstallLocation"), RRF_RT_REG_SZ, None, None, Some(&mut len)).is_err() {
                continue;
            }
            let mut text = vec![0u16; (len as usize).div_ceil(2)];
            if RegGetValueW(
                root,
                subkey,
                w!("InstallLocation"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut len),
            )
            .is_ok()
            {
                let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                if same_location(dir, &String::from_utf16_lossy(&text[..end])) {
                    return true;
                }
            }
        }
    }
    false
}
struct Internet(*mut std::ffi::c_void);
impl Internet {
    fn new(handle: *mut std::ffi::c_void) -> windows::core::Result<Self> {
        if handle.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for Internet {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}
/// Native Windows TLS/redirect support, without a C/C++ build dependency. Stream installers to disk.
/// `progress(done, total)` after every chunk (total from the server's Content-Length, when it sends one).
pub(super) fn download(
    url: &str,
    output: &mut impl std::io::Write,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), Box<dyn std::error::Error>> {
    if cfg!(test) {
        return Err("network disabled in tests".into());
    }
    let started = std::time::Instant::now();
    let url: Vec<u16> = url.encode_utf16().collect();
    unsafe {
        let mut parts = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            dwHostNameLength: u32::MAX,
            dwUrlPathLength: u32::MAX,
            dwExtraInfoLength: u32::MAX,
            ..Default::default()
        };
        WinHttpCrackUrl(&url, 0, &mut parts)?;
        let mut host = std::slice::from_raw_parts(parts.lpszHostName.0, parts.dwHostNameLength as usize).to_vec();
        host.push(0);
        let mut path = Vec::new();
        if parts.dwUrlPathLength != 0 {
            path.extend_from_slice(std::slice::from_raw_parts(parts.lpszUrlPath.0, parts.dwUrlPathLength as usize));
        }
        if parts.dwExtraInfoLength != 0 {
            path.extend_from_slice(std::slice::from_raw_parts(parts.lpszExtraInfo.0, parts.dwExtraInfoLength as usize));
        }
        if path.is_empty() {
            path.push('/' as u16);
        }
        path.push(0);
        let session = Internet::new(WinHttpOpen(
            w!("Lag-Updater"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 300_000, 300_000, 300_000, 300_000)?;
        let connection = Internet::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), parts.nPort, 0))?;
        let flags = if parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let request = Internet::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let (mut status, mut length) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut length,
            std::ptr::null_mut(),
        )?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}").into());
        }
        let (mut total, mut length) = (0u32, 4u32);
        let total = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut total as *mut u32).cast()),
            &mut length,
            std::ptr::null_mut(),
        )
        .ok()
        .map(|_| total as u64)
        .filter(|n| *n > 0);
        let mut done = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            // A stalled connection is caught by the 300 s WinHTTP receive timeout above; this cap only stops a
            // crawl. 2.0.0 capped the whole download at 300 s, so a 127 MB installer never finished below
            // ~3.5 Mbit/s and the update was retried (and lost) on every launch.
            if started.elapsed() > Duration::from_secs(3600) {
                return Err("download took over an hour".into());
            }
            let mut read = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read as usize])?;
            done += read as u64;
            progress(done, total);
        }
    }
    Ok(())
}
/// Silent; it starts Lag itself when it is done.
pub(super) fn run_installer(installer: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::{
        Foundation::CloseHandle,
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    };
    let file: Vec<u16> = installer.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: w!("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /AUTOSTART"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            log::warn!("[AppUpdate] installer did not start: {e}");
            return false;
        }
        if !info.hProcess.is_invalid() {
            let _ = CloseHandle(info.hProcess);
        }
    }
    log::info!("[AppUpdate] handed off to installer {} (silent) — exiting.", installer.display());
    true
}
