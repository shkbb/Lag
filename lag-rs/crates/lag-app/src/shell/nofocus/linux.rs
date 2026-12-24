//! `nofocus.rs` on Linux.
use crate::shell::surface::{self, Place};
use slint::winit_030::{
    winit::{event::WindowEvent, window::Window},
    WinitWindowAccessor,
};
use std::cell::Cell;

thread_local! {
    /// The mouse in physical pixels of the main window: no desktop tells where it is outside of Lag's windows.
    static POINTER: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}
/// The main window's events, before anything else sees them.
pub fn window_event(event: &WindowEvent) {
    if let WindowEvent::CursorMoved { position, .. } = event {
        POINTER.set(Some((position.x as i32, position.y as i32)));
    }
}
pub fn pointer() -> Option<(i32, i32)> {
    POINTER.get()
}
pub fn pointer_in(_window: &slint::Window) -> Option<(i32, i32)> {
    POINTER.get()
}
pub fn show_cursor(window: &slint::Window, shown: bool) {
    window.with_winit_window(|w| w.set_cursor_visible(shown));
}
/// Not 0 once there is a native window.
pub fn handle(window: &slint::Window) -> isize {
    if surface::of(window).is_some() {
        return 1;
    }
    window.with_winit_window(|w| u64::from(w.id()) as isize).unwrap_or(0)
}
pub fn is_active(window: &slint::Window) -> bool {
    if let Some(s) = surface::of(window) {
        return s.focused();
    }
    window.with_winit_window(Window::has_focus).unwrap_or(false)
}
/// (0, 0) = not known: under Wayland the desktop itself limits a window.
pub fn largest_window() -> (i32, i32) {
    let screen = lag_capture::linux::x11::is_session().then(surface::screen).flatten();
    screen.map_or((0, 0), |(w, h, _)| (w as i32, h as i32))
}
/// Two previews of a theme swap in place: only a desktop can order windows.
pub fn take_place_of(_window: &slint::Window, _old: isize) {}

// ---- Lag's windows above a game (the notification, the statistics, the strip)
/// One of Lag's windows above a game.
pub use surface::{make, sees_through};

pub fn activate(window: &slint::Window) -> bool {
    surface::of(window).is_some_and(|s| s.take_keyboard())
}
/// The desktop itself returns the keyboard to the window that had it.
pub fn give_back(_window: isize) -> bool {
    true
}
pub fn primary_screen() -> Option<(i32, i32, i32, i32)> {
    surface::screen().map(|(w, h, _)| (0, 0, w as i32, h as i32))
}
pub fn place_in_corner(window: &slint::Window, inset: i32) {
    if let Some(s) = surface::of(window) {
        s.place(Place::Corner(inset));
    }
}
/// The screen in use; panels of the desktop are covered too. None: nothing is taken from the window's own size, which
/// the desktop tells only once the window is shown.
pub fn cover_screen(window: &slint::Window, _front: isize) -> Option<(i32, i32, i32, i32)> {
    surface::of(window)?.place(Place::Cover);
    None
}
pub fn cancel_pending_creation(_window: &slint::Window) {}
/// Nothing can be kept out of a recording of the whole screen here: the desktop records what it shows.
pub fn apply_no_focus(window: &slint::Window, click_through: bool, _exclude_from_capture: bool) {
    if let Some(s) = surface::of(window) {
        s.input(click_through, false);
    }
}
pub fn allow_focus(window: &slint::Window, _exclude_from_capture: bool) {
    if let Some(s) = surface::of(window) {
        s.input(false, true);
    }
}
pub fn show_no_activate(window: &slint::Window) {
    if let Some(s) = surface::of(window) {
        s.show();
    }
}
pub fn park(window: &slint::Window) {
    if let Some(s) = surface::of(window) {
        s.hide();
    }
}
/// Another program's window is not known to Lag here.
pub fn foreground() -> (isize, u32) {
    (0, 0)
}
/// Layers are shown above every full-screen window.
pub fn exclusive_fullscreen() -> bool {
    false
}
