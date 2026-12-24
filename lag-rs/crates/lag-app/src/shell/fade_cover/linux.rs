//! `fade_cover.rs` on Linux: black over the window's own scene.
use crate::{AppWindow, ComponentHandle, PlayerVM, Weak};
use std::cell::RefCell;

thread_local! { static COVERED: RefCell<Option<Weak<AppWindow>>> = const { RefCell::new(None) }; }

pub fn show(ui: &AppWindow, alpha: u8) {
    COVERED.with(|c| *c.borrow_mut() = Some(ui.as_weak()));
    set_alpha(alpha);
}
pub fn set_alpha(alpha: u8) {
    if let Some(ui) = COVERED.with(|c| c.borrow().as_ref().and_then(|w| w.upgrade())) {
        ui.global::<PlayerVM>().set_cover(alpha as f32 / 255.0);
    }
}
pub fn hide() {
    set_alpha(0);
    COVERED.with(|c| *c.borrow_mut() = None);
}
