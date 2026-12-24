//! `frame.rs` on Linux: the compositor moves and resizes the window once it is asked to (winit).
use crate::{
    shell::{
        nofocus,
        tray::{themed_icon_rgba, IconStyle},
    },
    AppWindow, ComponentHandle, MainVM,
};
use slint::winit_030::{winit, WinitWindowAccessor};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    window::{CursorIcon, Icon, ResizeDirection, Window},
};

/// The edge that resizes, in logical pixels (as wide as on Windows).
const EDGE: f64 = 8.0;

/// Corners and shadow are the desktop's own. False while there is no window yet.
pub(crate) fn install(ui: &AppWindow) -> bool {
    nofocus::handle(ui.window()) != 0
}
pub(crate) fn set_chrome(ui: &AppWindow, _fullscreen: bool) -> bool {
    nofocus::handle(ui.window()) != 0
}
pub(crate) fn move_with_pointer(ui: &AppWindow) {
    // the second press of a double click: the desktop has the first one, Slint never counts two
    const DOUBLE: Duration = Duration::from_millis(400);
    thread_local! { static LAST: Cell<Option<Instant>> = const { Cell::new(None) }; }
    let now = Instant::now();
    if LAST.replace(Some(now)).is_some_and(|last| now - last < DOUBLE) {
        LAST.set(None);
        ui.window().set_maximized(!ui.window().is_maximized());
        return;
    }
    if let Some(Err(e)) = ui.window().with_winit_window(Window::drag_window) {
        log::debug!("[Shell] the window does not move: {e}");
    }
}
pub(crate) fn bring_to_front(ui: &AppWindow) {
    ui.window().with_winit_window(|w| {
        w.set_minimized(false);
        w.focus_window();
    });
}
/// X11's title bars and task lists; on Wayland the desktop takes the icon of the installed program.
pub(crate) fn set_icon(ui: &AppWindow, style: IconStyle) -> bool {
    let Some((rgba, w, h)) = themed_icon_rgba(style, 64) else { return false };
    let icon = Icon::from_rgba(rgba, w, h).ok();
    ui.window().with_winit_window(|window| window.set_window_icon(icon)).is_some()
}
/// Started into the tray: the window is not shown at all.
pub(crate) fn first_show(ui: &AppWindow, hidden: bool) -> Result<(), slint::PlatformError> {
    if hidden {
        return Ok(());
    }
    ui.show()
}
pub(crate) fn start_hidden(_ui: &AppWindow) {}

fn edge(at: (f64, f64), size: (f64, f64), wide: f64) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    let (left, top) = (at.0 < wide, at.1 < wide);
    let (right, bottom) = (at.0 >= size.0 - wide, at.1 >= size.1 - wide);
    Some(match (left, top, right, bottom) {
        (true, true, ..) => NorthWest,
        (_, true, true, _) => NorthEast,
        (true, .., true) => SouthWest,
        (_, _, true, true) => SouthEast,
        (true, ..) => West,
        (_, true, ..) => North,
        (_, _, true, _) => East,
        (.., true) => South,
        _ => return None,
    })
}
/// The main window's events come here first. True: the press resizes the window and nothing under it gets it.
pub(crate) fn on_event(ui: &AppWindow, event: &WindowEvent) -> bool {
    thread_local! { static ON_EDGE: Cell<Option<ResizeDirection>> = const { Cell::new(None) }; }
    let window = ui.window();
    match event {
        WindowEvent::CursorMoved { position, .. } => {
            let fixed = window.is_maximized() || window.is_minimized() || ui.global::<MainVM>().get_is_fullscreen();
            let size = window.size();
            let found = edge(
                (position.x, position.y),
                (size.width as f64, size.height as f64),
                EDGE * window.scale_factor() as f64,
            )
            .filter(|_| !fixed);
            if ON_EDGE.replace(found) != found {
                window.with_winit_window(|w| w.set_cursor(found.map_or(CursorIcon::Default, CursorIcon::from)));
            }
            false
        }
        WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
            ON_EDGE.get().is_some_and(|d| matches!(window.with_winit_window(|w| w.drag_resize_window(d)), Some(Ok(()))))
        }
        WindowEvent::CursorLeft { .. } => {
            ON_EDGE.set(None);
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edges_resize_and_the_middle_does_not() {
        let at = |x, y| edge((x, y), (1000.0, 600.0), 8.0);
        assert_eq!(at(500.0, 300.0), None);
        assert_eq!(at(2.0, 2.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(998.0, 2.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(2.0, 598.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(998.0, 598.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(500.0, 2.0), Some(ResizeDirection::North));
        assert_eq!(at(500.0, 595.0), Some(ResizeDirection::South));
        assert_eq!(at(7.9, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(992.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(at(8.0, 8.0), None);
    }
}
