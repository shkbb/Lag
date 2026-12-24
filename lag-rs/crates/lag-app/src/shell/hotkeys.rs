//! The global hotkeys (lag_service::hotkeys) tied to the app: what a key does here, and a key pressed in Lag's own
//! window while a new hotkey is being chosen (Linux).
use crate::{app_ctx::AppCtx, AppWindow, ComponentHandle, MainVM};
pub use lag_service::hotkeys::*;
use std::{rc::Rc, sync::Arc};

pub(super) fn sink(ui: &AppWindow) -> Sink {
    let ui = ui.as_weak();
    Arc::new(move |press| {
        let Some(ui) = ui.upgrade() else { return };
        let vm = ui.global::<MainVM>();
        match press {
            Press::Action(0) => vm.invoke_save_replay(),
            Press::Action(1) => vm.invoke_take_screenshot(),
            Press::Action(2) => vm.invoke_toggle_pause_recording(),
            Press::Action(3) => vm.invoke_toggle_recording(),
            Press::Action(4) => super::strip::toggle(),
            Press::Action(_) => {}
            Press::Talk(held) => vm.invoke_push_to_talk(held),
        }
    })
}
/// The keys as long as this lives; they follow the settings.
pub fn install(ui: &AppWindow, ctx: &Rc<AppCtx>) -> Rc<Hotkeys> {
    let keys = Rc::new(Hotkeys::new(&ctx.settings(), sink(ui)));
    let weak = Rc::downgrade(&keys);
    ctx.on_settings_changed(move |s| {
        if let Some(keys) = weak.upgrade() {
            keys.update(s);
        }
    });
    keys
}

#[cfg(target_os = "linux")]
#[path = "hotkeys/window.rs"]
mod window;
#[cfg(target_os = "linux")]
pub use window::window_key;
