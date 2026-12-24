//! `host.rs` on Windows: the native video window (mpv `wid`), the overlay window kept over it, keyboard focus and the
//! hidden cursor while the player is shown.
use super::*;
use crate::{shell::nofocus, PlayerOverlayWindow, Tr};
use lag_player::NativeVideoWindow;
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, IsIconic, IsWindowVisible, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
        WM_DPICHANGED, WM_MOVE, WM_NCDESTROY, WM_SIZE, WM_WINDOWPOSCHANGED,
    },
};

thread_local! {
    /// Screen position where the player hid the cursor; None = not hidden. See `cursor_proc`.
    static CURSOR_HIDDEN_AT: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

const CURSOR_SUBCLASS_ID: usize = 0x4c4143;

/// Owner, 2026-11-17: the hidden cursor flickered in fullscreen. Windows asks the window under the cursor for
/// its cursor (WM_SETCURSOR) not only on movement but also on repaints and window changes, and winit answered
/// with the arrow every time; the tick hid it again ~30 ms later. While the cursor is hidden and has not moved
/// since, our player windows now answer "no cursor" themselves. Any movement releases it at once.
unsafe extern "system" fn cursor_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{SetCursor, HTCLIENT, WM_SETCURSOR};
    if message == WM_SETCURSOR && (lp.0 as u32 & 0xFFFF) == HTCLIENT {
        if let Some(at) = CURSOR_HIDDEN_AT.with(|c| c.get()) {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() && (pt.x, pt.y) == at {
                unsafe {
                    let _ = SetCursor(None);
                }
                return LRESULT(1);
            }
            CURSOR_HIDDEN_AT.with(|c| c.set(None)); // moved: show it again (the window sets its own below)
        }
    } else if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(cursor_proc), id);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wp, lp) }
}

fn install_cursor_proc(hwnd: HWND) {
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(cursor_proc), CURSOR_SUBCLASS_ID, 0);
    }
}

fn release_cursor_hide() {
    CURSOR_HIDDEN_AT.with(|c| c.set(None));
}

/// Owner, 2026-11-17: "the cursor does not hide, neither with the buttons nor by itself". Slint only applies
/// `mouse-cursor` while it processes a pointer event, so switching it to `none` on an idle timer (no mouse
/// movement, by definition) never reached the screen. While the player wants it hidden and the cursor is
/// inside `area` over one of our windows, the cursor is cleared directly; the next real mouse move makes the
/// window set its cursor again and wakes the controls.
fn hide_cursor_over(area: RECT) {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, SetCursor, WindowFromPoint};
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err()
            || pt.x < area.left
            || pt.x >= area.right
            || pt.y < area.top
            || pt.y >= area.bottom
        {
            release_cursor_hide();
            return;
        }
        let under = WindowFromPoint(pt);
        let mut pid = 0u32;
        if under.0.is_null() {
            return;
        }
        GetWindowThreadProcessId(under, Some(&mut pid));
        if pid != GetCurrentProcessId() {
            release_cursor_hide();
            return; // another app's window is under the cursor: not ours to change
        }
        if CURSOR_HIDDEN_AT.with(|c| c.replace(Some((pt.x, pt.y)))) != Some((pt.x, pt.y)) {
            let _ = SetCursor(None);
        }
    }
}

/// Owner, 2026-11-17: no player key worked (Space, Esc, M, arrows). While the player page is up, keyboard
/// focus could sit on one of our child/owned windows (the native video surface, mpv's own child window or the
/// non-activating overlay), none of which handle keys - only the main window does (Slint key handlers, Esc in
/// main_vm). If the foreground window is ours and focus is on any other window of our process, focus goes back
/// to the main window. Every focus owner change is logged once (class name) to see who takes it.
/// Only focus inside the player's own windows (child surfaces of the main window, mpv's child window, the overlay)
/// is pulled back. Owner, 2026-11-17: the themed tray menu (another window of ours) opened and closed at once
/// and the main window jumped to the front - this pulled the focus away from the menu.
fn keep_keyboard_focus(main: HWND, overlay: Option<HWND>, last: &RefCell<String>) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };
    unsafe {
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(0, &mut gti).is_err() {
            return;
        }
        let focus = gti.hwndFocus;
        if focus.0.is_null() {
            return;
        }
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(focus, Some(&mut pid));
        if pid != GetCurrentProcessId() {
            return; // another app is in front: not ours to touch
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(focus, &mut buf).max(0) as usize;
        let class = String::from_utf16_lossy(&buf[..n]);
        if *last.borrow() != class {
            log::info!("[Player] keyboard focus on window class '{class}'");
            *last.borrow_mut() = class;
        }
        if focus == main {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::IsChild;
        let in_player =
            IsChild(main, focus).as_bool() || overlay.is_some_and(|ov| focus == ov || IsChild(ov, focus).as_bool());
        if !in_player {
            return; // tray menu, dialogs, splash...: leave them their focus
        }
        let me = GetCurrentThreadId();
        let attached = thread != me && AttachThreadInput(me, thread, true).as_bool();
        let _ = SetFocus(Some(main));
        if attached {
            let _ = AttachThreadInput(me, thread, false);
        }
    }
}

pub(in crate::views::player) struct NativeHost {
    pub(in crate::views::player) main_hwnd: HWND,
    pub(in crate::views::player) surface: NativeVideoWindow,
    pub(in crate::views::player) overlay: PlayerOverlayWindow,
    pub(in crate::views::player) last_overlay_rect: Cell<(i32, i32, i32, i32)>,
    pub(in crate::views::player) overlay_shown: Cell<bool>,
    /// Fullscreen while playing with no controls on screen: the full-screen transparent overlay window is hidden
    /// so DWM does not blend it with every 3440x1440 frame. Mouse movement over the video brings it back.
    pub(in crate::views::player) overlay_suppressed: Cell<bool>,
    /// When the player page became the current page: the video and the overlay (separate native windows that
    /// cannot take part in the page's slide/fade) wait until the page transition has finished, so the page
    /// animates in like every other page instead of the video popping up first (owner, 2026-11-18).
    pub(in crate::views::player) page_entered_at: Cell<Option<Instant>>,
    last_focus_class: RefCell<String>,
    /// Fullscreen idle: when the controls went away (their fade-out must finish before the overlay window hides).
    idle_since: Cell<Option<Instant>>,
    /// The OS cursor at the last tick and when it last moved (fullscreen cursor idle).
    cursor_last: Cell<(i32, i32)>,
    cursor_moved_at: Cell<Instant>,
    /// The overlay window that already has `cursor_proc`.
    cursor_proc_on: Cell<isize>,
}

/// The page transition in app.slint (PageLayer: opacity + slide, 220 ms).
const PAGE_TRANSITION: Duration = Duration::from_millis(220);

unsafe extern "system" fn main_host_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    let result = unsafe { DefSubclassProc(hwnd, message, wp, lp) };
    if matches!(message, WM_MOVE | WM_SIZE | WM_WINDOWPOSCHANGED | WM_DPICHANGED) {
        HOST_SYNC.with(|cb| {
            let cb = cb.borrow().clone();
            if let Some(cb) = cb {
                cb();
            }
        });
    } else if message == WM_NCDESTROY {
        HOST_SYNC.with(|cb| {
            *cb.borrow_mut() = None;
        });
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(main_host_proc), id);
        }
    }
    result
}

impl NativeHost {
    pub(in crate::views::player) fn controls<'a>(&'a self, _ui: &'a AppWindow) -> PlayerOverlayVM<'a> {
        self.overlay.global::<PlayerOverlayVM>()
    }
    /// The number of the video window, for mpv.
    pub(in crate::views::player) fn wid(&self) -> isize {
        self.surface.wid()
    }
    pub(in crate::views::player) fn video_visible(&self) -> bool {
        self.surface.is_visible()
    }
    /// The controls are needed again (fullscreen).
    pub(in crate::views::player) fn wake(&self) {
        self.overlay_suppressed.set(false);
    }
    /// The theme and the language of the settings.
    pub(in crate::views::player) fn follow_settings(&self, ui: &AppWindow, theme: &str) {
        self.overlay.set_theme_mode(theme.into());
        self.overlay.global::<Tr>().set_rev(ui.global::<Tr>().get_rev());
    }
    /// Every tick while the page is shown: keyboard focus, the overlay window and the cursor when nothing moves.
    pub(in crate::views::player) fn follow_pointer(&self, ui: &AppWindow, playing: bool, pinned: bool) {
        let mvm = ui.global::<MainVM>();
        keep_keyboard_focus(self.main_hwnd, nofocus::hwnd(self.overlay.window()), &self.last_focus_class);
        {
            let ovm = self.overlay.global::<PlayerOverlayVM>();
            let idle = mvm.get_is_fullscreen() && playing && !ovm.get_controls() && !ovm.get_sidebar() && !pinned;
            if idle {
                let since = self.idle_since.get().unwrap_or_else(|| {
                    let now = Instant::now();
                    self.idle_since.set(Some(now));
                    now
                });
                // 300 ms > the 250 ms fade-out of the bar / clip list: hide the window only after it played
                if since.elapsed() >= Duration::from_millis(300) {
                    if !self.overlay_suppressed.get() {
                        // hidden by inactivity -> keep the cursor hidden over the main window too
                        ui.global::<PlayerVM>().set_cursor_hidden(ovm.get_cursor_idle());
                    }
                    self.overlay_suppressed.set(true);
                }
            } else {
                self.idle_since.set(None);
                if !mvm.get_is_fullscreen() || !playing {
                    self.overlay_suppressed.set(false); // windowed, or paused (the big play button must show)
                }
            }
            // keep the cursor hidden while idle and playing (see hide_cursor_over). Owner, 2026-11-17:
            // windowed worked, fullscreen did not - there the hide depended on a main-window Slint timer
            // that only a pointer event over the main window started (and the overlay hiding under a
            // still cursor sends none that counts). Idle is now measured here from the OS cursor itself.
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() && self.cursor_last.get() != (pt.x, pt.y) {
                self.cursor_last.set((pt.x, pt.y));
                self.cursor_moved_at.set(Instant::now());
            }
            if playing && mvm.get_current_page() == Page::Player {
                let mut area = RECT::default();
                let still = self.cursor_moved_at.get().elapsed() >= Duration::from_millis(2500);
                let target = if self.overlay_shown.get() && ovm.get_cursor_idle() {
                    nofocus::hwnd(self.overlay.window())
                } else if mvm.get_is_fullscreen() && still && !pinned {
                    Some(self.main_hwnd)
                } else {
                    None
                };
                if let Some(ov) = nofocus::hwnd(self.overlay.window()) {
                    if self.cursor_proc_on.get() != ov.0 as isize {
                        install_cursor_proc(ov);
                        self.cursor_proc_on.set(ov.0 as isize);
                    }
                }
                match target {
                    Some(w) if unsafe { GetWindowRect(w, &mut area) }.is_ok() => hide_cursor_over(area),
                    _ => release_cursor_hide(),
                }
            } else {
                release_cursor_hide();
            }
        }
    }
    /// `Ok(None)`: the main window has no native window yet (or never, in headless checks).
    pub(in crate::views::player) fn new(ui: &AppWindow, ctx: &Rc<AppCtx>) -> Result<Option<Self>, lag_player::Error> {
        let Some(main_hwnd) = nofocus::hwnd(ui.window()) else { return Ok(None) };
        let surface = NativeVideoWindow::new(main_hwnd.0 as isize)?;
        let overlay = PlayerOverlayWindow::new()
            .map_err(|e| lag_player::Error(format!("PlayerOverlayWindow init failed: {e}")))?;

        overlay.global::<Tr>().on_t(|key, _rev| lag_core::i18n::tr(&key).into());
        overlay.global::<Tr>().set_rev(ui.global::<Tr>().get_rev());
        overlay.set_theme_mode(ui.get_theme_mode());

        wire_controls(ui, &overlay.global::<PlayerOverlayVM>());
        fill_sidebar(&overlay.global::<PlayerOverlayVM>(), ctx);

        unsafe {
            let _ = SetWindowSubclass(main_hwnd, Some(main_host_proc), 0x4c4148, 0);
            install_cursor_proc(main_hwnd);
        }

        Ok(Some(Self {
            main_hwnd,
            surface,
            overlay,
            last_overlay_rect: Cell::new((0, 0, 0, 0)),
            overlay_shown: Cell::new(false),
            overlay_suppressed: Cell::new(false),
            page_entered_at: Cell::new(None),
            last_focus_class: RefCell::default(),
            idle_since: Cell::new(None),
            cursor_last: Cell::new((i32::MIN, i32::MIN)),
            cursor_moved_at: Cell::new(Instant::now()),
            cursor_proc_on: Cell::new(0),
        }))
    }

    pub(in crate::views::player) fn sync(
        &self,
        ui: &AppWindow,
        logical_rect: (f32, f32, f32, f32),
        fs_transition: bool,
        video_ready: bool,
    ) {
        let occluder = OCCLUDER.with(|o| o.get());
        let vm = ui.global::<PlayerVM>();
        let mvm = ui.global::<MainVM>();
        let is_fullscreen = mvm.get_is_fullscreen();
        let scale = ui.window().scale_factor();

        let (nx, ny, nw, nh) = logical_to_physical_rect(
            logical_rect.0,
            logical_rect.1,
            logical_rect.2,
            logical_rect.3,
            scale,
            if is_fullscreen { 0.0 } else { 1.0 },
        );
        let (ox, oy, ow, oh) =
            logical_to_physical_rect(logical_rect.0, logical_rect.1, logical_rect.2, logical_rect.3, scale, 0.0);

        let minimized = ui.window().is_minimized() || unsafe { IsIconic(self.main_hwnd).as_bool() };
        let visible = ui.window().is_visible() && unsafe { IsWindowVisible(self.main_hwnd).as_bool() };
        let page_is_player = mvm.get_current_page() == Page::Player;
        match (page_is_player, self.page_entered_at.get()) {
            (true, None) => self.page_entered_at.set(Some(Instant::now())),
            (false, Some(_)) => self.page_entered_at.set(None),
            _ => {}
        }
        // fullscreen switches happen on the player page itself: no page transition to wait for
        let page_settling = !is_fullscreen && self.page_entered_at.get().is_some_and(|t| t.elapsed() < PAGE_TRANSITION);
        let vis = SurfaceVisibility {
            page_is_player: page_is_player && !page_settling,
            window_visible: visible,
            window_minimized: minimized,
            fs_transition,
            has_clip: vm.get_has_clip(),
            is_image: vm.get_is_image(),
            video_ready,
            width_px: ow,
            height_px: oh,
        };

        // Size the surface even while hidden: mpv builds its swapchain at the window's size when the first
        // frame arrives; a 1x1 hidden surface made it build tiny and visibly rescale on show.
        if nw > 0 && nh > 0 && !fs_transition {
            self.surface.set_bounds(nx, ny, nw, nh);
        }
        // Cut floating main-window UI (capture flyout) out of the video instead of hiding it under the surface.
        let hole = occluder.and_then(|(x, y, w, h)| {
            let (px, py, pw, ph) = logical_to_physical_rect(x, y, w, h, scale, 0.0);
            let (l, t) = ((px - nx).max(0), (py - ny).max(0));
            let (r, b) = ((px + pw - nx).min(nw), (py + ph - ny).min(nh));
            (r > l && b > t).then_some((l, t, r - l, b - t))
        });
        // the video frame (views/player.slint) is 12 px rounded with a 1 px border and the surface sits 1 px
        // inside it: clip to the inner 11 px radius so no square corner shows; fullscreen is square
        self.surface.set_corner_radius(if is_fullscreen { 0 } else { (11.0 * scale).round() as i32 });
        self.surface.set_exclusion(hole);
        if vis.show_native() && nw > 0 && nh > 0 {
            self.surface.show();
        } else {
            self.surface.hide();
        }

        if vis.show_overlay() && !(is_fullscreen && self.overlay_suppressed.get()) {
            let mut pt = POINT { x: ox, y: oy };
            unsafe {
                let _ = ClientToScreen(self.main_hwnd, &mut pt);
            }
            let target = (pt.x, pt.y, ow.max(1), oh.max(1));

            if !self.overlay_shown.get() {
                nofocus::apply_owned_no_focus(self.overlay.window(), self.main_hwnd);
                let _ = self.overlay.show();
                nofocus::apply_owned_no_focus(self.overlay.window(), self.main_hwnd);
                nofocus::show_owned_no_activate(self.overlay.window());
                self.overlay_shown.set(true);
                self.last_overlay_rect.set((0, 0, 0, 0));
            }
            if nofocus::hwnd(self.overlay.window()).is_some() && self.last_overlay_rect.get() != target {
                if let Some(ov_hwnd) = nofocus::hwnd(self.overlay.window()) {
                    nofocus::apply_owned_no_focus(self.overlay.window(), self.main_hwnd);
                    unsafe {
                        let _ = SetWindowPos(
                            ov_hwnd,
                            None,
                            target.0,
                            target.1,
                            target.2,
                            target.3,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                    self.last_overlay_rect.set(target);
                }
            }
        } else if self.overlay_shown.get() {
            let _ = self.overlay.hide();
            self.overlay_shown.set(false);
        }
    }

    /// The mouse left the video without a word to the controls: they hide.
    pub(in crate::views::player) fn check_cursor_auto_hide(&self, ui: &AppWindow, pinned: bool) {
        let is_fullscreen = ui.global::<MainVM>().get_is_fullscreen();
        if !self.overlay_shown.get() || pinned {
            return;
        }
        let ovm = self.overlay.global::<PlayerOverlayVM>();
        if !ovm.get_controls() && !(is_fullscreen && ovm.get_sidebar()) {
            return;
        }
        let Some(ov_hwnd) = nofocus::hwnd(self.overlay.window()) else {
            return;
        };
        let mut pt = POINT::default();
        let mut rect = RECT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok()
                && GetWindowRect(ov_hwnd, &mut rect).is_ok()
                && (pt.x < rect.left || pt.x >= rect.right || pt.y < rect.top || pt.y >= rect.bottom)
            {
                ovm.set_controls(false);
                if is_fullscreen {
                    ovm.set_sidebar(false);
                }
            }
        }
    }
}

impl Drop for NativeHost {
    fn drop(&mut self) {
        HOST_SYNC.with(|cb| {
            *cb.borrow_mut() = None;
        });
        let _ = self.overlay.hide();
        self.surface.destroy();
    }
}
