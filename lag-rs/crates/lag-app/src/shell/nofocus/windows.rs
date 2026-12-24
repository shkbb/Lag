//! `nofocus.rs` on Windows: Lag's own windows with styles that never activate.
//! Mirrors Services/ToastService.cs and Views/StatsHudWindow.cs native non-activating overlay styles.
//! Call immediately before showing an overlay AND after its HWND exists. A thread-local CBT hook
//! stamps styles during CreateWindowEx, closing the C# first-show activation race. No GUI is created
//! by this helper. It also supports shell-B's click-through/capture-excluded HUD.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, Copy)]
struct Config {
    click_through: bool,
    exclude: bool,
    topmost: bool,
    owner: isize,
    /// May take the keyboard (the strip): created quietly like the others, then let go by `allow_focus`.
    focusable: bool,
}
#[derive(Default)]
struct Hooks {
    hook: Option<HHOOK>,
    /// Overlays whose native window does not exist yet, in the order they will be created. A queue: with one
    /// slot, a toast and the HUD first shown in the same turn left one of the two unguarded.
    pending: Vec<(usize, Config)>,
    overlays: Vec<(HWND, Config)>,
}
thread_local! {
    static HOOKS: RefCell<Hooks> = RefCell::default();
}
fn key(window: &slint::Window) -> usize {
    window as *const slint::Window as usize
}
pub fn hwnd(window: &slint::Window) -> Option<HWND> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}
fn styles(config: Config) -> u32 {
    let mut style = WS_EX_TOOLWINDOW.0;
    if !config.focusable {
        style |= WS_EX_NOACTIVATE.0;
    }
    if config.topmost {
        style |= WS_EX_TOPMOST.0;
    }
    if config.click_through {
        style |= WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0;
    }
    style
}
fn cleared_styles(config: Config) -> u32 {
    let mut style = WS_EX_APPWINDOW.0;
    if !config.topmost {
        style |= WS_EX_TOPMOST.0;
    }
    if config.focusable {
        style |= WS_EX_NOACTIVATE.0;
    }
    style
}
/// Keeps the overlay styles when winit rewrites GWL_EXSTYLE, and every show / move non-activating.
fn guard(hwnd: HWND, config: Config) {
    let bits = usize::from(config.click_through)
        | (usize::from(config.exclude) << 1)
        | (usize::from(config.topmost) << 2)
        | (usize::from(config.focusable) << 3);
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(overlay_proc), 0x4c4147, bits);
    }
}
fn stamp(hwnd: HWND, config: Config) {
    guard(hwnd, config);
    unsafe {
        if config.owner != 0 {
            let _ = SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, config.owner);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let cleared = ex & !cleared_styles(config);
        SetWindowLongW(hwnd, GWL_EXSTYLE, (cleared | styles(config)) as i32);
        let affinity = if config.exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        let mut current = 0u32;
        if GetWindowDisplayAffinity(hwnd, &mut current).is_err() || current != affinity.0 {
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
        }
        let z = if config.topmost { HWND_TOPMOST } else { HWND_TOP };
        let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED);
    }
}
unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    bits: usize,
) -> LRESULT {
    let config = Config {
        click_through: bits & 1 != 0,
        exclude: bits & 2 != 0,
        topmost: bits & 4 != 0,
        owner: 0,
        focusable: bits & 8 != 0,
    };
    // Alt is still down when Alt+F6 opens the strip: letting go of it there would open a window menu it has not got
    if config.focusable && message == WM_SYSCOMMAND && wp.0 as u32 & 0xfff0 == SC_KEYMENU {
        return LRESULT(0);
    }
    if message == WM_MOUSEACTIVATE && !config.focusable {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if message == WM_STYLECHANGING && wp.0 as i32 == GWL_EXSTYLE.0 {
        let style = unsafe { &mut *(lp.0 as *mut STYLESTRUCT) };
        let cleared = style.styleNew & !cleared_styles(config);
        style.styleNew = cleared | styles(config);
    }
    if message == WM_WINDOWPOSCHANGING && !config.focusable {
        let position = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
        position.flags |= SWP_NOACTIVATE;
    }
    if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(overlay_proc), id);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}
unsafe extern "system" fn cbt(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HCBT_CREATEWND as i32 {
        let create = unsafe { &mut *(lp.0 as *mut CBT_CREATEWNDW) };
        let cs = unsafe { &mut *create.lpcs };
        let hwnd = HWND(wp.0 as *mut _);
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) };
        // Renderer helper/dummy windows must not consume the Slint overlay's guard.
        if cs.style as u32 & WS_CHILD.0 == 0
            && String::from_utf16_lossy(&class[..len.max(0) as usize]) == "Window Class"
        {
            let config = HOOKS.with(|hooks| {
                let mut hooks = hooks.borrow_mut();
                if hooks.pending.is_empty() {
                    return None;
                }
                let (_, config) = hooks.pending.remove(0);
                hooks.overlays.push((hwnd, config));
                Some(config)
            });
            if let Some(config) = config {
                if config.owner != 0 {
                    cs.hwndParent = HWND(config.owner as *mut _);
                }
                let cleared = cs.dwExStyle.0 & !cleared_styles(config);
                cs.dwExStyle = windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(cleared | styles(config));
                unsafe {
                    SetWindowLongW(hwnd, GWL_EXSTYLE, cs.dwExStyle.0 as i32);
                }
                // From the very first message, not only once the caller sees the HWND: winit rewrites the styles
                // (dropping WS_EX_NOACTIVATE) and calls ShowWindow(SW_SHOW) before that, which asks for activation.
                guard(hwnd, config);
            }
        }
    } else if code == HCBT_ACTIVATE as i32 {
        if HOOKS.with(|hooks| hooks.borrow().overlays.iter().any(|(hwnd, _)| hwnd.0 as usize == wp.0)) {
            log::info!("[Overlay] Windows tried to activate an overlay window; refused.");
            return LRESULT(1);
        }
    } else if code == HCBT_DESTROYWND as i32 {
        HOOKS.with(|hooks| hooks.borrow_mut().overlays.retain(|(hwnd, _)| hwnd.0 as usize != wp.0));
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}
pub fn cancel_pending_creation(window: &slint::Window) {
    HOOKS.with(|hooks| hooks.borrow_mut().pending.retain(|(k, _)| *k != key(window)));
}
fn apply_config(window: &slint::Window, config: Config) {
    if let Some(hwnd) = hwnd(window) {
        cancel_pending_creation(window);
        stamp(hwnd, config);
    } else {
        HOOKS.with(|hooks| {
            let mut hooks = hooks.borrow_mut();
            if hooks.hook.is_none() {
                hooks.hook = unsafe {
                    SetWindowsHookExW(WH_CBT, Some(cbt), None, windows::Win32::System::Threading::GetCurrentThreadId())
                }
                .ok();
            }
            // A failed creation hook must never fall back to a potentially activating first show.
            assert!(hooks.hook.is_some(), "Cannot guarantee non-activating overlay creation");
            match hooks.pending.iter_mut().find(|(k, _)| *k == key(window)) {
                Some((_, armed)) => *armed = config,
                None => hooks.pending.push((key(window), config)),
            }
        });
    }
}
/// One of Lag's windows above a game.
pub fn make<T: crate::ui_twin::rt::TwinComponent>() -> Result<T, slint::PlatformError> {
    T::new()
}
/// Reusable toast/HUD contract. On a not-yet-created window this arms the next top-level creation
/// on this UI thread: callers must immediately show that overlay, without creating another window.
pub fn apply_no_focus(window: &slint::Window, click_through: bool, exclude_from_capture: bool) {
    apply_config(
        window,
        Config { click_through, exclude: exclude_from_capture, topmost: true, owner: 0, focusable: false },
    );
}
/// The strip over the game: an existing overlay window made by `apply_no_focus` may take the keyboard from now on.
/// It stays above the game and off the taskbar.
pub fn allow_focus(window: &slint::Window, exclude_from_capture: bool) {
    let Some(hwnd) = hwnd(window) else { return };
    HOOKS.with(|hooks| hooks.borrow_mut().overlays.retain(|(h, _)| *h != hwnd));
    stamp(
        hwnd,
        Config { click_through: false, exclude: exclude_from_capture, topmost: true, owner: 0, focusable: true },
    );
}
/// Non-activating owned popup window (no WS_EX_TOPMOST; follows owner Z-order).
pub fn apply_owned_no_focus(window: &slint::Window, owner: HWND) {
    apply_config(
        window,
        Config { click_through: false, exclude: false, topmost: false, owner: owner.0 as isize, focusable: false },
    );
}
pub fn show_no_activate(window: &slint::Window) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
        }
    }
}
/// Hides the native window; Slint still counts it as shown, so the next `show_no_activate` needs no new window.
pub fn park(window: &slint::Window) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}
/// The window that has the keyboard now, and its process.
pub fn foreground() -> (isize, u32) {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (hwnd.0 as isize, pid)
    }
}
pub fn show_owned_no_activate(window: &slint::Window) {
    if let Some(hwnd) = hwnd(window) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
        }
    }
}
pub fn exclusive_fullscreen() -> bool {
    unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState() }.is_ok_and(|state| state.0 == 3)
}

/// The number of the native window (HWND), 0 = there is none (yet).
pub fn handle(window: &slint::Window) -> isize {
    hwnd(window).map_or(0, |h| h.0 as isize)
}
/// It has the keyboard.
pub fn is_active(window: &slint::Window) -> bool {
    hwnd(window).is_some_and(|h| unsafe { GetForegroundWindow() } == h)
}
/// Takes the keyboard and the mouse; false when Windows did not give them.
pub fn activate(window: &slint::Window) -> bool {
    hwnd(window).is_some_and(|hwnd| unsafe {
        let _ = SetForegroundWindow(hwnd);
        // a game keeps the mouse inside its window or in one spot: free it
        let _ = ClipCursor(None);
        GetForegroundWindow() == hwnd
    })
}
/// The keyboard goes back to the window that had it (`foreground`); false when that window is gone.
pub fn give_back(window: isize) -> bool {
    let window = HWND(window as *mut _);
    unsafe { IsWindow(Some(window)).as_bool() && SetForegroundWindow(window).as_bool() }
}
/// The mouse on the screen.
pub fn pointer() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| (p.x, p.y))
}
/// The mouse in physical pixels of the window (may be outside it).
pub fn pointer_in(window: &slint::Window) -> Option<(i32, i32)> {
    let hwnd = hwnd(window)?;
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p).ok()?;
        ScreenToClient(hwnd, &mut p).as_bool().then_some((p.x, p.y))
    }
}
/// The size of a maximized window, (0, 0) = not known.
pub fn largest_window() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXMAXIMIZED), GetSystemMetrics(SM_CYMAXIMIZED)) }
}
fn monitor(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then_some(info)
}
fn primary() -> Option<MONITORINFO> {
    monitor(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}
/// Whether what is below shows through a half transparent window.
pub fn sees_through() -> bool {
    true
}
/// The main monitor: left, top, width, height.
pub fn primary_screen() -> Option<(i32, i32, i32, i32)> {
    let r = primary()?.rcMonitor;
    Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}
/// The top right corner of the main monitor's free area, `inset` physical pixels from its edges.
pub fn place_in_corner(window: &slint::Window, inset: i32) {
    let (Some(hwnd), Some(info)) = (hwnd(window), primary()) else { return };
    let mut rect = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                info.rcWork.right - (rect.right - rect.left) - inset,
                info.rcWork.top + inset,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}
/// Covers the whole screen of the window `front`. Returns the part of it that is free (x, y, width, height in
/// physical pixels of this window): all of it above a full-screen game, without the taskbar elsewhere.
pub fn cover_screen(window: &slint::Window, front: isize) -> Option<(i32, i32, i32, i32)> {
    let hwnd = hwnd(window)?;
    let front = HWND(front as *mut _);
    let info = monitor(unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY) })?;
    let screen = info.rcMonitor;
    let mut rect = RECT::default();
    // the desktop itself fills the screen too, under the taskbar
    let ordinary = unsafe { front == GetShellWindow() || IsZoomed(front).as_bool() };
    let covers = !ordinary
        && unsafe { GetWindowRect(front, &mut rect) }.is_ok()
        && rect.left <= screen.left
        && rect.top <= screen.top
        && rect.right >= screen.right
        && rect.bottom >= screen.bottom;
    let free = if covers { screen } else { info.rcWork };
    unsafe {
        // One row more than the screen has: NVIDIA's driver takes an OpenGL window of exactly the screen's size for a
        // full-screen game and flips it to the display by itself, without its transparency.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            screen.left,
            screen.top,
            screen.right - screen.left,
            screen.bottom - screen.top + 1,
            SWP_NOACTIVATE,
        );
    }
    Some((free.left - screen.left, free.top - screen.top, free.right - free.left, free.bottom - free.top))
}
/// Directly below the window that is above `old`: `old`'s own spot in the window order.
pub fn take_place_of(window: &slint::Window, old: isize) {
    let Some(me) = hwnd(window) else { return };
    unsafe {
        let above = GetWindow(HWND(old as *mut _), GW_HWNDPREV).ok().filter(|h| *h != me);
        let _ = SetWindowPos(me, Some(above.unwrap_or(HWND_TOP)), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlays_never_activate_and_hud_is_click_through() {
        for click_through in [false, true] {
            let s = styles(Config { click_through, exclude: true, topmost: true, owner: 0, focusable: false });
            assert_eq!(s & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0);
            assert_eq!(s & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0);
            assert_eq!(s & WS_EX_TOPMOST.0, WS_EX_TOPMOST.0);
            assert_eq!(s & WS_EX_TRANSPARENT.0 != 0, click_through);
            assert_eq!(s & WS_EX_LAYERED.0 != 0, click_through);
        }
        let owned =
            styles(Config { click_through: false, exclude: false, topmost: false, owner: 123, focusable: false });
        assert_eq!(owned & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0);
        assert_eq!(owned & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0);
        assert_eq!(owned & WS_EX_TOPMOST.0, 0);
        assert_eq!(owned & WS_EX_APPWINDOW.0, 0);
        // the strip takes the keyboard on purpose; never WS_EX_LAYERED (invisible above some games)
        let strip = Config { click_through: false, exclude: false, topmost: true, owner: 0, focusable: true };
        assert_eq!(styles(strip), WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0);
        assert_ne!(cleared_styles(strip) & WS_EX_NOACTIVATE.0, 0);
    }
}
