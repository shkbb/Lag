//! `frame.rs` on Windows.
use crate::{
    shell::{
        nofocus,
        tray::{themed_icon_rgba, IconStyle},
    },
    AppWindow, ComponentHandle, MainVM,
};
use std::cell::RefCell;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{Input::KeyboardAndMouse::ReleaseCapture, WindowsAndMessaging::*},
};

/// Round corners (DWMWA_WINDOW_CORNER_PREFERENCE) and the wide resize zone. False while the window has no HWND yet.
pub(crate) fn install(ui: &AppWindow) -> bool {
    set_chrome(ui, ui.global::<MainVM>().get_is_fullscreen()) && install_resize_border(ui)
}

/// Windowed: rounded corners + the system 1 px border. Fullscreen: square corners and no border (owner,
/// 2026-11-17: "fullscreen is not quite full, a pixel or two strip around the whole window" - Win11 keeps
/// rounding and outlining a borderless-fullscreen window that is not maximized).
pub(crate) fn set_chrome(ui: &AppWindow, fullscreen: bool) -> bool {
    let Some(hwnd) = nofocus::hwnd(ui.window()) else { return false };
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    };
    let pref = if fullscreen { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
    // DWMWA_COLOR_NONE = 0xFFFFFFFE, DWMWA_COLOR_DEFAULT = 0xFFFFFFFF
    let border: u32 = if fullscreen { 0xFFFF_FFFE } else { 0xFFFF_FFFF };
    let ok = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        )
    }
    .is_ok();
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4) };
    if !ok {
        log::warn!("[Shell] window corners: DwmSetWindowAttribute failed");
    }
    ok
}

/// Frameless window resize zone (owner, 2026-11-17: "you have to catch one stupid pixel to resize"). The
/// system frame used to give an ~8 px grab border; without it only the 1 px edge resized. Hit-testing the
/// outer 8 px (DPI-scaled) of the client area as edges/corners restores it. Not when maximized/fullscreen.
unsafe extern "system" fn resize_border_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    use windows::Win32::UI::Shell::DefSubclassProc;
    let r = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if msg != WM_NCHITTEST || r.0 != HTCLIENT as isize {
        return r;
    }
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            return r;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & WS_SIZEBOX.0 == 0 {
            return r;
        } // fullscreen / not resizable
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return r;
        }
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(96) as i32;
        let b = 8 * dpi / 96;
        let x = (lp.0 & 0xFFFF) as i16 as i32;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
        let (l, t, rr, bb) = (x < rc.left + b, y < rc.top + b, x >= rc.right - b, y >= rc.bottom - b);
        let code = match (l, t, rr, bb) {
            (true, true, _, _) => HTTOPLEFT,
            (_, true, true, _) => HTTOPRIGHT,
            (true, _, _, true) => HTBOTTOMLEFT,
            (_, _, true, true) => HTBOTTOMRIGHT,
            (true, _, _, _) => HTLEFT,
            (_, _, true, _) => HTRIGHT,
            (_, true, _, _) => HTTOP,
            (_, _, _, true) => HTBOTTOM,
            _ => return r,
        };
        LRESULT(code as isize)
    }
}
fn install_resize_border(ui: &AppWindow) -> bool {
    let Some(hwnd) = nofocus::hwnd(ui.window()) else { return false };
    unsafe { windows::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(resize_border_proc), 0x4c4152, 0).as_bool() }
}
/// Dragging the title bar of our own. Returns when the button is let go (Windows' modal move loop).
pub(crate) fn move_with_pointer(ui: &AppWindow) {
    if let Some(hwnd) = nofocus::hwnd(ui.window()) {
        unsafe {
            let _ = ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
        }
    }
}
pub(crate) fn bring_to_front(ui: &AppWindow) {
    if let Some(hwnd) = nofocus::hwnd(ui.window()) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

thread_local! { static WINDOW_ICONS: std::cell::Cell<[isize; 2]> = const { std::cell::Cell::new([0, 0]) }; }

/// Taskbar / Alt+Tab / title icons of the main window for the theme (WM_SETICON small + big, each from its own
/// .ico entry). Returns false while the window has no HWND yet.
pub(crate) fn set_icon(ui: &AppWindow, style: IconStyle) -> bool {
    let Some(hwnd) = nofocus::hwnd(ui.window()) else { return false };
    let small = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let big = unsafe { GetSystemMetrics(SM_CXICON) }.max(32) as u32;
    let make = |size: u32| themed_icon_rgba(style, size).and_then(|(px, w, h)| hicon_from_rgba(&px, w, h));
    let (Some(s), Some(b)) = (make(small), make(big)) else { return false };
    unsafe {
        let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(s.0 as isize)));
        let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(b.0 as isize)));
    }
    let old = WINDOW_ICONS.with(|c| c.replace([s.0 as isize, b.0 as isize]));
    for h in old {
        if h != 0 {
            unsafe {
                let _ = DestroyIcon(HICON(h as *mut _));
            }
        }
    }
    true
}

fn hicon_from_rgba(rgba: &[u8], w: u32, h: u32) -> Option<HICON> {
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    };
    if rgba.len() < (w * h * 4) as usize {
        return None;
    }
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(color.0));
            return None;
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = s[3];
        }
        let mask = CreateBitmap(w as i32, h as i32, 1, 1, None);
        let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

// ui.run() is in the immutable shared main.rs. Guard its first native creation before it shows,
// matching C#'s minimized/no-taskbar startup, then hide on the first event-loop turn.
thread_local! {static STARTUP_HOOK: RefCell<Option<HHOOK>> = const {RefCell::new(None)};}
unsafe extern "system" fn startup_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HCBT_CREATEWND as i32 {
        let create = unsafe { &mut *(lp.0 as *mut CBT_CREATEWNDW) };
        let cs = unsafe { &mut *create.lpcs };
        if cs.style as u32 & WS_CHILD.0 == 0
            && !cs.lpszName.is_null()
            && unsafe { cs.lpszName.to_string() }.is_ok_and(|s| s == "Lag")
        {
            cs.style |= WS_MINIMIZE.0 as i32;
            cs.dwExStyle = (cs.dwExStyle & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        }
    }
    if code == HCBT_ACTIVATE as i32 {
        let mut title = [0u16; 16];
        let n = unsafe { GetWindowTextW(HWND(wp.0 as *mut _), &mut title) };
        if n > 0 && String::from_utf16_lossy(&title[..n as usize]) == "Lag" {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
/// The first show of the window stays out of sight: Lag starts in the tray.
pub(crate) fn start_hidden(ui: &AppWindow) {
    STARTUP_HOOK.with(|h| {
        *h.borrow_mut() = unsafe {
            SetWindowsHookExW(WH_CBT, Some(startup_hook), None, windows::Win32::System::Threading::GetCurrentThreadId())
        }
        .ok()
    });
    ui.window().set_minimized(true);
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
            if let Some(hwnd) = nofocus::hwnd(ui.window()) {
                unsafe {
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    SetWindowLongPtrW(
                        hwnd,
                        GWL_EXSTYLE,
                        (ex & !((WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize)) | WS_EX_APPWINDOW.0 as isize,
                    );
                }
            }
        }
        STARTUP_HOOK.with(|h| {
            if let Some(h) = h.borrow_mut().take() {
                unsafe {
                    let _ = UnhookWindowsHookEx(h);
                }
            }
        });
    });
}
/// The window is shown at once; started into the tray, `start_hidden` keeps it out of sight.
pub(crate) fn first_show(ui: &AppWindow, _hidden: bool) -> Result<(), slint::PlatformError> {
    ui.show()
}
