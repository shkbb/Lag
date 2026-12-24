//! `screenshot.rs` on Windows: GDI CopyFromScreen.
use std::mem::size_of;
use windows::{
    core::BOOL,
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::*,
    },
};

#[derive(Default)]
struct Search {
    requested: Option<String>,
    matched: Option<(HMONITOR, RECT)>,
    primary: Option<(HMONITOR, RECT)>,
}
unsafe extern "system" fn monitor(mon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // The callback is synchronous; data points to Search for the full enumeration.
    let search = unsafe { &mut *(data.0 as *mut Search) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(mon, &mut info.monitorInfo) }.as_bool() {
        if info.monitorInfo.dwFlags & 1 != 0 {
            search.primary = Some((mon, info.monitorInfo.rcMonitor));
        }
        let name = String::from_utf16_lossy(&info.szDevice[..info.szDevice.iter().position(|c| *c == 0).unwrap_or(32)]);
        if search.requested.as_deref() == Some(&name) {
            search.matched = Some((mon, info.monitorInfo.rcMonitor));
        }
    }
    true.into()
}
pub(super) fn capture(device: Option<String>) -> Result<image::RgbaImage, String> {
    let mut search = Search { requested: device, ..Search::default() };
    unsafe { EnumDisplayMonitors(None, None, Some(monitor), LPARAM((&mut search as *mut Search) as isize)) }
        .ok()
        .map_err(|e| e.to_string())?;
    let (screen, bounds) = search.matched.or(search.primary).ok_or("No monitor")?;
    // GDI cuts the light of an HDR screen off at white
    if lag_capture::hdr::screen(screen.0 as isize).is_some() {
        match lag_capture::hdr::still(screen.0 as isize) {
            Ok((w, h, pixels)) => return image::RgbaImage::from_raw(w, h, pixels).ok_or_else(|| "too small".into()),
            Err(e) => log::warn!("[Screenshot] HDR screen: {e}"),
        }
    }
    let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    if w <= 0 || h <= 0 {
        return Err("Invalid monitor bounds".into());
    }
    struct Gdi {
        screen: HDC,
        memory: HDC,
        bitmap: HBITMAP,
        previous: HGDIOBJ,
    }
    impl Drop for Gdi {
        fn drop(&mut self) {
            unsafe {
                if !self.previous.is_invalid() {
                    SelectObject(self.memory, self.previous);
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(self.bitmap.into());
                }
                if !self.memory.is_invalid() {
                    let _ = DeleteDC(self.memory);
                }
                if !self.screen.is_invalid() {
                    ReleaseDC(None, self.screen);
                }
            }
        }
    }
    let mut g = Gdi {
        screen: unsafe { GetDC(None) },
        memory: HDC::default(),
        bitmap: HBITMAP::default(),
        previous: HGDIOBJ::default(),
    };
    if g.screen.is_invalid() {
        return Err("GetDC failed".into());
    }
    g.memory = unsafe { CreateCompatibleDC(Some(g.screen)) };
    g.bitmap = unsafe { CreateCompatibleBitmap(g.screen, w, h) };
    if g.memory.is_invalid() || g.bitmap.is_invalid() {
        return Err("CreateCompatibleBitmap failed".into());
    }
    g.previous = unsafe { SelectObject(g.memory, g.bitmap.into()) };
    unsafe { BitBlt(g.memory, 0, 0, w, h, Some(g.screen), bounds.left, bounds.top, SRCCOPY) }
        .map_err(|e| e.to_string())?;
    unsafe {
        SelectObject(g.memory, g.previous);
    }
    g.previous = HGDIOBJ::default();
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let bytes = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or("Screenshot too large")?;
    let mut pixels = vec![0u8; bytes];
    if unsafe {
        GetDIBits(g.screen, g.bitmap, 0, h as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS)
    } != h
    {
        return Err("GetDIBits failed".into());
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    drop(g);
    image::RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or_else(|| "Screenshot too small".into())
}
