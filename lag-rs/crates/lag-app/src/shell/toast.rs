//! Mirrors Services/ToastService.cs: sequential six-pending queue, exclusive-fullscreen suppression,
//! 2400ms visible, 220/260ms fade; primary monitor work area, 24 physical-pixel inset.
//!
//! ONE window for the whole run (like Discord's overlay): made at start-up, then only shown and hidden with
//! non-activating calls. A new window per toast was made and first shown in the middle of a game,
//! and a game that pauses when it loses the keyboard (The Witcher) sometimes paused (owner, 2026-12-22).
use super::nofocus;
use crate::ToastWindow;
use crate::ComponentHandle;
use slint::{Timer, TimerMode};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::Duration,
};

const MAX_PENDING: usize = 6;
/// Physical pixels from the corner of the screen.
const INSET: i32 = 24;
const VISIBLE_MS: u64 = 2400;
const FADE_OUT_MS: u64 = 260;
/// After the fade: the last, fully transparent frame is drawn before the window is hidden, so the next toast
/// does not flash the end of this one.
const SETTLE_MS: u64 = 60;
#[derive(Clone)]
struct Request {
    title: String,
    subtitle: String,
    icon: String,
    accent: String,
}
#[derive(Default)]
struct State {
    queue: VecDeque<Request>,
    window: Option<ToastWindow>,
    /// The native window exists, guarded and hidden: a toast may be shown.
    ready: bool,
    /// A toast is on the screen (or fading out).
    busy: bool,
    theme: String,
    timer: Timer,
    /// Frames the window has drawn so far (never counted if the renderer cannot tell).
    frames: Option<Rc<Cell<u32>>>,
}
thread_local! { static STATE: Rc<RefCell<State>> = Rc::new(RefCell::new(State { theme: "dark".into(), ..State::default() })); }

/// Makes the (invisible) window ahead of the first toast, before any game is in front.
pub fn prepare() {
    STATE.with(create);
}
/// Drops the window while the event loop's services still exist (see shell::shutdown).
pub fn shutdown() {
    STATE.with(|state| {
        let mut s = state.borrow_mut();
        s.timer.stop();
        s.queue.clear();
        s.ready = false;
        s.busy = false;
        let window = s.window.take();
        drop(s);
        if let Some(window) = window {
            nofocus::cancel_pending_creation(window.window());
            let _ = window.hide();
        }
    });
}
/// UI-thread API. Background callers must marshal via invoke_from_event_loop (as recorder does).
pub fn show(title: String, subtitle: String, icon: &str, accent: &str) {
    STATE.with(|state| {
        enqueue(&mut state.borrow_mut().queue, Request { title, subtitle, icon: icon.into(), accent: accent.into() });
        create(state);
        pump(state);
    });
}
fn enqueue<T>(queue: &mut VecDeque<T>, request: T) {
    if queue.len() >= MAX_PENDING {
        queue.pop_front();
    }
    queue.push_back(request);
}
pub fn set_theme(theme: &str) {
    STATE.with(|state| {
        let mut s = state.borrow_mut();
        s.theme = theme.into();
        if let Some(window) = &s.window {
            window.set_theme_mode(theme.into());
        }
    });
}
/// Never takes the keyboard, not even when clicked. NOT click-through: that needs WS_EX_LAYERED, and with it the
/// notification did not appear above The Witcher at all (owner, 2026-12-22), though every frame was drawn.
fn guard(window: &slint::Window) {
    nofocus::apply_no_focus(window, false, false);
}
fn create(state: &Rc<RefCell<State>>) {
    if state.borrow().window.is_some() {
        return;
    }
    let window = match nofocus::make::<ToastWindow>() {
        Ok(window) => window,
        Err(e) => {
            log::warn!("[Toast] no notification window: {e}");
            state.borrow_mut().queue.clear();
            return;
        }
    };
    window.set_theme_mode(state.borrow().theme.clone().into());
    let frames = Rc::new(Cell::new(0u32));
    let counter = frames.clone();
    let counted = window.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) {
            counter.set(counter.get().wrapping_add(1));
        }
    });
    state.borrow_mut().frames = counted.is_ok().then_some(frames);
    // Apply BEFORE show: the hook guards the native window from its creation on. `shown` is false, so whatever
    // is drawn before it is parked is fully transparent.
    guard(window.window());
    if let Err(e) = window.show() {
        nofocus::cancel_pending_creation(window.window());
        log::warn!("[Toast] no notification window: {e}");
        state.borrow_mut().queue.clear();
        return;
    }
    state.borrow_mut().window = Some(window);
    wait_native(state, 0);
}
/// The event loop makes the native window on one of its next turns.
fn wait_native(state: &Rc<RefCell<State>>, attempts: u32) {
    let made = {
        let s = state.borrow();
        let Some(window) = &s.window else {
            return;
        };
        let made = nofocus::handle(window.window()) != 0;
        if made {
            guard(window.window());
            nofocus::park(window.window());
        }
        made
    };
    if made {
        state.borrow_mut().ready = true;
        pump(state);
    } else if attempts < 120 {
        later(state, 16, move |state| wait_native(state, attempts + 1));
    } else {
        log::warn!("[Toast] the notification window was not created");
        let window = state.borrow_mut().window.take();
        if let Some(window) = window {
            nofocus::cancel_pending_creation(window.window());
            let _ = window.hide();
        }
        state.borrow_mut().queue.clear();
    }
}
fn later(state: &Rc<RefCell<State>>, ms: u64, f: impl Fn(&Rc<RefCell<State>>) + 'static) {
    let weak = Rc::downgrade(state);
    state.borrow().timer.start(TimerMode::SingleShot, Duration::from_millis(ms), move || {
        if let Some(state) = weak.upgrade() {
            f(&state);
        }
    });
}
fn pump(state: &Rc<RefCell<State>>) {
    loop {
        let request = {
            let mut s = state.borrow_mut();
            if s.busy || !s.ready {
                return;
            }
            s.queue.pop_front()
        };
        let Some(request) = request else {
            return;
        };
        if nofocus::exclusive_fullscreen() {
            log::info!("[Toast] exclusive-fullscreen app running — sound-only (skipped visual toast).");
            continue;
        }
        let before = nofocus::foreground();
        {
            let mut s = state.borrow_mut();
            let Some(window) = &s.window else {
                return;
            };
            window.set_heading(request.title.into());
            window.set_subtitle(request.subtitle.into());
            window.set_glyph(request.icon.into());
            window.set_accent(request.accent.into());
            window.set_fading_out(false);
            guard(window.window());
            if let Some(size) = natural_size(window.window()) {
                window.window().set_size(size);
            }
            nofocus::place_in_corner(window.window(), INSET);
            nofocus::show_no_activate(window.window());
            window.set_shown(true);
            window.window().request_redraw();
            s.busy = true;
        }
        watch_foreground(before);
        watch_drawn(state);
        later(state, VISIBLE_MS, fade_out);
        return;
    }
}
/// The size the theme's toast wants for the current text. Slint computes it by itself only for a window's
/// first show, and this one lives on.
pub(crate) fn natural_size(window: &slint::Window) -> Option<slint::PhysicalSize> {
    use i_slint_core::{item_tree::ItemTreeRc, items::Orientation, window::WindowInner};
    let inner = WindowInner::from_pub(window);
    // the subtitle is a conditional element: it exists for the layout only once the tree is brought up to date
    inner.ensure_tree_instantiated();
    let component = inner.try_component()?;
    let component = ItemTreeRc::borrow_pin(&component);
    let scale = window.scale_factor();
    let pixels = |o| (component.as_ref().layout_info(o).preferred_bounded() * scale).ceil() as u32;
    let (w, h) = (pixels(Orientation::Horizontal), pixels(Orientation::Vertical));
    (w > 0 && h > 0).then(|| slint::PhysicalSize::new(w, h))
}
/// A notification must never take the keyboard from the game: says so in the log when it changed hands just
/// after one appeared, with who has it now.
fn watch_foreground(before: (isize, u32)) {
    Timer::single_shot(Duration::from_millis(150), move || {
        let now = nofocus::foreground();
        if now != before {
            let own = if now.1 == std::process::id() { " (Lag itself)" } else { "" };
            log::warn!(
                "[Toast] the active window changed within 150 ms of a notification: pid {} -> pid {}{own}",
                before.1,
                now.1
            );
        }
    });
}
/// A notification nobody can see looks exactly like no notification: says so in the log when the window was
/// shown and drew nothing.
fn watch_drawn(state: &Rc<RefCell<State>>) {
    let Some(frames) = state.borrow().frames.clone() else {
        return;
    };
    let before = frames.get();
    Timer::single_shot(Duration::from_millis(400), move || match frames.get().wrapping_sub(before) {
        0 => log::warn!("[Toast] shown, but the window drew nothing."),
        n => log::info!("[Toast] shown ({n} frames)."),
    });
}
fn fade_out(state: &Rc<RefCell<State>>) {
    if let Some(window) = &state.borrow().window {
        window.set_fading_out(true);
        window.set_shown(false);
    }
    later(state, FADE_OUT_MS + SETTLE_MS, finish);
}
fn finish(state: &Rc<RefCell<State>>) {
    {
        let mut s = state.borrow_mut();
        s.busy = false;
        if let Some(window) = &s.window {
            nofocus::park(window.window());
        }
    }
    pump(state);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn burst_drops_oldest_pending_and_preserves_fifo() {
        let mut queue = VecDeque::new();
        for n in 0..10 {
            enqueue(&mut queue, n);
        }
        assert_eq!(queue.into_iter().collect::<Vec<_>>(), vec![4, 5, 6, 7, 8, 9]);
        assert_eq!((VISIBLE_MS, FADE_OUT_MS), (2400, 260));
    }
}
