//! `gpucheck.rs` on Windows.
pub(super) use crate::{
    shell::hotkeys::probe_hook,
    stall_probe::{profile, report, start, Probe},
    views::editor::overlay_for_checks as editor_overlay,
};

/// One real key event through SendInput. Only F13-F24 and the left modifiers: no application binds those,
/// so injecting them while the owner plays changes nothing outside Lag. Returns the foreground process name.
pub(super) fn send_key(key: &str, mode: &str) -> Result<String, String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let vk: u16 = match key.to_ascii_uppercase().as_str() {
        "LCTRL" => 0xA2,
        "LSHIFT" => 0xA0,
        "LALT" => 0xA4,
        k => match k.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
            Some(n @ 13..=24) => 0x70 + n - 1,
            _ => return Err("only F13-F24, LCTRL, LSHIFT, LALT are allowed".into()),
        },
    };
    let ev = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs: Vec<INPUT> = match mode {
        "down" => vec![ev(false)],
        "up" => vec![ev(true)],
        _ => vec![ev(false), ev(true)],
    };
    // from a worker thread, like a real keyboard: the UI thread keeps pumping while the hook chain runs
    let sent = std::thread::spawn(move || unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) })
        .join()
        .unwrap_or(0);
    let inputs_len = if mode == "down" || mode == "up" { 1 } else { 2 };
    if sent as usize != inputs_len {
        return Err(format!("SendInput sent {sent}/{inputs_len}"));
    }
    Ok(foreground_process())
}

fn foreground_process() -> String {
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return format!("pid {pid}") };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let name =
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok()
            {
                String::from_utf16_lossy(&buf[..len as usize]).rsplit(['\\', '/']).next().unwrap_or("").to_string()
            } else {
                format!("pid {pid}")
            };
        let _ = windows::Win32::Foundation::CloseHandle(h);
        name
    }
}

/// The desktop under the window's rectangle, into a PNG.
pub(super) fn screen(window: &slint::Window, path: &str) -> Option<(u32, u32)> {
    let (w, h, px) = crate::shell::nofocus::hwnd(window).and_then(screen_grab)?;
    image::save_buffer(path, &px, w, h, image::ColorType::Rgba8).ok()?;
    Some((w, h))
}
/// What the user sees over `hwnd`'s rect right now (screen DC copy): includes child/owned native windows.
fn screen_grab(hwnd: windows::Win32::Foundation::HWND) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY).is_ok();
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if !ok || lines == 0 {
            return None;
        }
        for c in px.as_chunks_mut::<4>().0 {
            c.swap(0, 2); // BGRA -> RGBA
            c[3] = 255;
        }
        Some((w as u32, h as u32, px))
    }
}
