//! UI-thread state the player shares with other pages: hiding the cursor over the video, the rect of floating
//! UI that must be cut out of the video, the fullscreen fade, scripted input in self-checks.

use crate::shell::nofocus;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Runs a fullscreen switch (the boxed closure) behind a fade to black.
pub(super) type FullscreenFade = Rc<dyn Fn(Box<dyn FnOnce()>)>;

thread_local! {
    pub(super) static HOST_SYNC: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    /// Visible main-window UI floating over the video area (window coords, logical px).
    pub(super) static OCCLUDER: Cell<Option<(f32, f32, f32, f32)>> = const { Cell::new(None) };
    /// Set by `init`: runs a fullscreen toggle behind a fade to black when video is on screen.
    pub(super) static FULLSCREEN_FADE: RefCell<Option<FullscreenFade>> = const { RefCell::new(None) };
    /// Screen position of the cursor at the last pointer event the player UI saw (see `synthetic_pointer_move`).
    pub(super) static LAST_POINTER: Cell<(i32, i32)> = const { Cell::new((i32::MIN, i32::MIN)) };
    /// `--ui-check` / `--gpu-check` feed pointer events without moving the OS cursor: every one is real.
    pub(super) static SCRIPTED_INPUT: Cell<bool> = const { Cell::new(false) };
}

/// Visible main-window UI floating over a video area (window coords, logical px), shared with the editor.
#[cfg(windows)]
pub(crate) fn occluder_rect() -> Option<(f32, f32, f32, f32)> {
    OCCLUDER.with(|o| o.get())
}

pub(crate) fn mark_scripted_input() {
    SCRIPTED_INPUT.with(|s| s.set(true));
}

/// True when the OS cursor has not moved since the previous call. Windows sends a fake WM_MOUSEMOVE whenever
/// a window under a still cursor is shown, hidden or moved (the overlay window going away in fullscreen);
/// those must not count as "the user moved the mouse" or the controls/cursor never stay hidden.
pub(super) fn synthetic_pointer_move() -> bool {
    if SCRIPTED_INPUT.with(|s| s.get()) {
        return false;
    }
    let Some(at) = nofocus::pointer() else { return false };
    LAST_POINTER.with(|last| last.replace(at) == at)
}

/// Fullscreen switch with the video faded to black first (owner: the resize/rescale moment must not be
/// visible; "fade to black and back like other players"). Without visible video it switches at once.
pub fn toggle_fullscreen_with_fade(apply: Box<dyn FnOnce()>) {
    let fade = FULLSCREEN_FADE.with(|f| f.borrow().clone());
    match fade {
        Some(fade) => fade(apply),
        None => apply(),
    }
}
