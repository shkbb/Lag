//! Port of `ViewModels/SettingsViewModel.cs` ApplyStartWithWindows / ApplyDisableGameMode.
use crate::app_ctx::AppCtx;
use std::{cell::Cell, rc::Rc};

#[cfg(windows)]
#[path = "autostart/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "autostart/linux.rs"]
mod os;

/// Listen for actual setting transitions; initialization and unrelated edits never write anything.
pub fn init(ctx: &Rc<AppCtx>) {
    let s = ctx.settings();
    let previous = Cell::new((s.start_with_windows, s.disable_game_mode));
    ctx.on_settings_changed(move |s| {
        let next = (s.start_with_windows, s.disable_game_mode);
        let old = previous.replace(next);
        if old.0 != next.0 {
            if let Err(e) = start_with_system(next.0) {
                log::warn!("Failed to update 'Start with Windows': {e}");
            }
        }
        if old.1 != next.1 {
            if let Err(e) = disable_game_mode(next.1) {
                log::warn!("Failed to toggle Game Mode: {e}");
            }
        }
    });
}
// Never exercised by headless tests: they must not change how the owner's system starts.
fn start_with_system(enable: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    os::start_with_system(enable)
}
fn disable_game_mode(disable: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    os::disable_game_mode(disable)
}
