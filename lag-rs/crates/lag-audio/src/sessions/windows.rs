//! Mirrors Services/AudioSessionService.cs and process selection in WasapiAudioSource.cs.
use super::AudioApp;
use crate::{
    wasapi::{enumerator, wide, Apartment},
    Result,
};
use std::{collections::HashMap, path::Path};
use windows::{
    core::{Interface, BOOL, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM},
        Media::Audio::*,
        Storage::FileSystem::*,
        System::{Com::CLSCTX_ALL, Diagnostics::ToolHelp::*, Threading::*},
        UI::WindowsAndMessaging::*,
    },
};
pub fn get_active_audio_apps() -> Vec<AudioApp> {
    let run = || -> Result<Vec<AudioApp>> {
        let _com = Apartment::mta()?;
        let d = unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        let manager: IAudioSessionManager2 = unsafe { d.Activate(CLSCTX_ALL, None)? };
        let sessions = unsafe { manager.GetSessionEnumerator()? };
        let mut found = HashMap::new();
        for i in 0..unsafe { sessions.GetCount()? } {
            let get = || -> Result<Option<AudioApp>> {
                unsafe {
                    let session = sessions.GetSession(i)?;
                    if session.GetState()? != AudioSessionStateActive {
                        return Ok(None);
                    }
                    let pid = session.cast::<IAudioSessionControl2>()?.GetProcessId()?;
                    if pid == 0 || pid == GetCurrentProcessId() {
                        return Ok(None);
                    }
                    let path = process_image_path(pid);
                    let fallback = processes().into_iter().find(|p| p.0 == pid).map(|p| p.1);
                    let exe = path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name())
                        .map(|s| s.to_string_lossy().into_owned())
                        .or(fallback);
                    let Some(exe) = exe else {
                        return Ok(None);
                    };
                    let name = Path::new(&exe).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    let display_name = path.as_deref().and_then(file_description).unwrap_or(name);
                    let icon_png = path.as_deref().and_then(icons::extract);
                    Ok(Some(AudioApp { exe_name: exe, display_name, icon_png }))
                }
            };
            if let Ok(Some(app)) = get() {
                found.entry(app.exe_name.to_lowercase()).or_insert(app);
            }
        }
        let mut apps: Vec<_> = found.into_values().collect();
        apps.sort_by_key(|a| a.display_name.to_lowercase());
        Ok(apps)
    };
    run().unwrap_or_else(|e| {
        log::debug!("[AudioSessionService] Session enumeration failed: {e}");
        Vec::new()
    })
}
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut n = buffer.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buffer.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok().map(|_| String::from_utf16_lossy(&buffer[..n as usize]))
    }
}
/// When a running process was created (100 ns units): PID + this names one process for ever. None = no such process
/// (any more); 0 = it runs, but Windows does not let us look (anti-cheat, another user).
pub(crate) fn process_created(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{E_ACCESSDENIED, FILETIME, STILL_ACTIVE};
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(e) => return (e.code() == E_ACCESSDENIED).then_some(0),
        };
        let mut code = 0;
        // A dead process can still be opened while somebody holds a handle to it.
        let runs = GetExitCodeProcess(h, &mut code).is_err() || code == STILL_ACTIVE.0 as u32;
        let (mut created, mut other) = (FILETIME::default(), [FILETIME::default(); 3]);
        let [exit, kernel, user] = &mut other;
        let known = GetProcessTimes(h, &mut created, exit, kernel, user).is_ok();
        let _ = CloseHandle(h);
        let time = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
        runs.then_some(if known { time } else { 0 })
    }
}
/// (PID, exe name, parent PID) of every process. The parent may be long gone and its PID reused.
fn processes() -> Vec<(u32, String, u32)> {
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut out = Vec::new();
        if Process32FirstW(h, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|&v| v == 0).unwrap_or(e.szExeFile.len());
                out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..n]), e.th32ParentProcessID));
                if Process32NextW(h, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(h);
        out
    }
}
/// Sample all render devices, including apps routed away from the default output.
/// Run only on the monitor MTA, never on the capture or UI thread.
pub(crate) fn render_peaks() -> Result<HashMap<u32, f32>> {
    let mut peaks = HashMap::<u32, f32>::new();
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let Ok(device) = devices.Item(i) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = manager.GetSessionEnumerator() else { continue };
            for j in 0..list.GetCount().unwrap_or(0) {
                let Ok(s) = list.GetSession(j) else { continue };
                if s.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(pid) = s.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId()) else { continue };
                if pid == 0 {
                    continue;
                }
                let Ok(peak) = s.cast::<Endpoints::IAudioMeterInformation>().and_then(|m| m.GetPeakValue()) else {
                    continue;
                };
                peaks.entry(pid).and_modify(|p| *p = p.max(peak)).or_insert(peak);
            }
        }
    }
    // Process loopback includes children (Discord's audio renderer has its own PID).
    if peaks.values().any(|p| *p > 0.0001) {
        let parents: HashMap<_, _> = processes().into_iter().map(|(pid, _, parent)| (pid, parent)).collect();
        for (mut pid, peak) in peaks.clone() {
            for _ in 0..32 {
                let Some(&parent) = parents.get(&pid) else { break };
                if parent == 0 || parent == pid || !parents.contains_key(&parent) || !older(parent, pid) {
                    break;
                }
                peaks.entry(parent).and_modify(|p| *p = p.max(peak)).or_insert(peak);
                pid = parent;
            }
        }
    }
    Ok(peaks)
}
/// A real parent is older than its child; a younger one only got the PID of the dead parent.
fn older(parent: u32, child: u32) -> bool {
    match (process_created(parent), process_created(child)) {
        (Some(p), Some(c)) => p == 0 || c == 0 || p <= c,
        _ => false,
    }
}
/// The process to capture for an app: the one with its window, else its first one; of a tree of processes with the
/// same name (Discord, browsers) always the root, because the sound comes from another branch of the tree.
pub fn find_process(exe: &str) -> Option<u32> {
    let name = if exe.to_lowercase().ends_with(".exe") { exe.to_owned() } else { format!("{exe}.exe") };
    let parents: HashMap<u32, u32> =
        processes().into_iter().filter(|(_, n, _)| n.eq_ignore_ascii_case(&name)).map(|p| (p.0, p.2)).collect();
    if parents.is_empty() {
        return None;
    }
    let mut candidates: Vec<u32> = parents.keys().copied().collect();
    candidates.sort_by_key(|pid| process_created(*pid));
    let mut state = (candidates, None);
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let state = &mut *(param.0 as *mut (Vec<u32>, Option<u32>));
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if state.0.contains(&pid) && IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() {
            state.1 = Some(pid);
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&mut state as *mut (Vec<u32>, Option<u32>)) as isize));
    }
    let mut pid = state.1.or_else(|| state.0.first().copied())?;
    for _ in 0..32 {
        match parents.get(&pid) {
            Some(&parent) if parent != pid && parents.contains_key(&parent) && older(parent, pid) => pid = parent,
            _ => break,
        }
    }
    Some(pid)
}
fn file_description(path: &str) -> Option<String> {
    unsafe {
        let path = wide(path);
        let n = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if n == 0 {
            return None;
        }
        let mut data = vec![0u8; n as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, n, data.as_mut_ptr().cast()).ok()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0;
        if !VerQueryValueW(data.as_ptr().cast(), windows::core::w!("\\VarFileInfo\\Translation"), &mut p, &mut len)
            .as_bool()
            || len < 4
        {
            return None;
        }
        let translations = std::slice::from_raw_parts(p.cast::<u16>(), len as usize / 2);
        for t in translations.as_chunks::<2>().0.iter() {
            let key = wide(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", t[0], t[1]));
            if VerQueryValueW(data.as_ptr().cast(), PCWSTR(key.as_ptr()), &mut p, &mut len).as_bool() && len > 1 {
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.cast::<u16>(), len as usize - 1))
                    .trim()
                    .to_owned();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }
}
mod icons {
    use super::*;
    use windows::Win32::{Graphics::Gdi::*, UI::Shell::*};
    pub fn extract(path: &str) -> Option<Vec<u8>> {
        unsafe {
            let path = wide(path);
            let mut info = SHFILEINFOW::default();
            if SHGetFileInfoW(
                PCWSTR(path.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            ) == 0
            {
                return None;
            }
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DestroyIcon(info.hIcon);
                return None;
            }
            let bitmap = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 32,
                    biHeight: -32,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let result = if let Ok(bmp) = CreateDIBSection(Some(dc), &bitmap, DIB_RGB_COLORS, &mut pixels, None, 0) {
                let old = SelectObject(dc, HGDIOBJ(bmp.0));
                std::ptr::write_bytes(pixels, 0, 4096);
                let ok = DrawIconEx(dc, 0, 0, info.hIcon, 32, 32, 0, None, DI_NORMAL).is_ok();
                let data = std::slice::from_raw_parts(pixels.cast::<u8>(), 4096).to_vec();
                SelectObject(dc, old);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                if ok {
                    png(&data)
                } else {
                    None
                }
            } else {
                None
            };
            let _ = DeleteDC(dc);
            let _ = DestroyIcon(info.hIcon);
            result
        }
    }
    unsafe fn png(bgra: &[u8]) -> Option<Vec<u8>> {
        use lag_ffi::ffmpeg as f;
        let codec = f::avcodec_find_encoder(f::AV_CODEC_ID_PNG);
        if codec.is_null() {
            return None;
        }
        let mut ctx = f::avcodec_alloc_context3(codec);
        let mut frame = f::av_frame_alloc();
        let mut packet = f::av_packet_alloc();
        let result = (|| {
            if ctx.is_null() || frame.is_null() || packet.is_null() {
                return None;
            }
            (*ctx).width = 32;
            (*ctx).height = 32;
            (*ctx).pix_fmt = f::AV_PIX_FMT_RGBA;
            (*ctx).time_base = f::AVRational { num: 1, den: 1 };
            if f::avcodec_open2(ctx, codec, std::ptr::null_mut()) < 0 {
                return None;
            }
            (*frame).width = 32;
            (*frame).height = 32;
            (*frame).format = f::AV_PIX_FMT_RGBA;
            if f::av_frame_get_buffer(frame, 0) < 0 {
                return None;
            }
            for y in 0..32 {
                for x in 0..32 {
                    let s = &bgra[(y * 32 + x) * 4..][..4];
                    let p = (*frame).data[0].add(y * (*frame).linesize[0] as usize + x * 4);
                    std::ptr::copy_nonoverlapping([s[2], s[1], s[0], s[3]].as_ptr(), p, 4);
                }
            }
            if f::avcodec_send_frame(ctx, frame) < 0 || f::avcodec_receive_packet(ctx, packet) < 0 {
                return None;
            }
            Some(std::slice::from_raw_parts((*packet).data, (*packet).size as usize).to_vec())
        })();
        f::av_packet_free(&mut packet);
        f::av_frame_free(&mut frame);
        f::avcodec_free_context(&mut ctx);
        result
    }
}
