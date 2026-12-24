//! Where the player's video and its controls are. Windows: a native video window (mpv `wid`) and an overlay window
//! kept over it. Linux: both are part of the page.

use super::{globals::*, session::*, sidebar::*};
use crate::ComponentHandle;
use crate::{app_ctx::AppCtx, AppWindow, LibraryVM, MainVM, Page, PlayerOverlayVM, PlayerVM};
use std::rc::Rc;

#[cfg(windows)]
#[path = "host/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "host/linux.rs"]
mod os;
pub(super) use os::*;

/// Converts logical Slint rectangle to physical pixels, optionally insetting by `inset_logical`
/// (e.g. 1px windowed border).
pub(crate) fn logical_to_physical_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    inset_logical: f32,
) -> (i32, i32, i32, i32) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let inset = inset_logical.max(0.0);
    let lx = x + inset;
    let ly = y + inset;
    let lw = (w - inset * 2.0).max(0.0);
    let lh = (h - inset * 2.0).max(0.0);
    let px = (lx * scale).round() as i32;
    let py = (ly * scale).round() as i32;
    let pr = ((lx + lw) * scale).round() as i32;
    let pb = ((ly + lh) * scale).round() as i32;
    (px, py, (pr - px).max(0), (pb - py).max(0))
}

/// What the controls over the video show.
pub(super) fn sync_controls(ui: &AppWindow, ovm: &PlayerOverlayVM) {
    let vm = ui.global::<PlayerVM>();
    let mvm = ui.global::<MainVM>();
    ovm.set_has_clip(vm.get_has_clip());
    ovm.set_is_playing(vm.get_is_playing());
    ovm.set_is_loading(vm.get_is_loading());
    ovm.set_is_image(vm.get_is_image());
    ovm.set_is_fullscreen(mvm.get_is_fullscreen());
    ovm.set_path(vm.get_path());
    ovm.set_time_text(vm.get_time_text());
    if !ovm.get_dragging() {
        ovm.set_position(vm.get_position());
    }
    ovm.set_volume(vm.get_volume());
    ovm.set_muted(vm.get_muted());
    ovm.set_speed(vm.get_speed());
    ovm.set_audio_track(vm.get_audio_track());
    ovm.set_audio_track_count(vm.get_audio_track_count());
    ovm.set_discord_track(vm.get_discord_track());
    ovm.set_error(vm.get_error());
    ovm.set_library_loading(ui.global::<LibraryVM>().get_is_loading());
}

/// The controls' callbacks go to PlayerVM / MainVM / LibraryVM of the main window.
fn wire_controls(ui: &AppWindow, ovm: &PlayerOverlayVM) {
    ovm.on_synthetic_move(synthetic_pointer_move);
    {
        let weak = ui.as_weak();
        ovm.on_toggle(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_toggle();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_stop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_stop();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_seek(move |pos, exact| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().set_position(pos);
                ui.global::<PlayerVM>().invoke_seek(pos, exact);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_skip(move |delta| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_skip(delta);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_next(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_next();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_play_clip(move |path| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_play_clip(path);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_edit(move |path| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_edit(path);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_show_in_folder(move |path| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<LibraryVM>().invoke_context_show_in_folder(path);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_delete_clip(move |path| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<LibraryVM>().invoke_context_delete(path);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_volume_changed(move |vol| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().set_volume(vol);
                ui.global::<PlayerVM>().invoke_volume_changed(vol);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_mute(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_mute();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_speed_changed(move |speed| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_speed_changed(speed);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_audio_changed(move |idx| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().invoke_audio_changed(idx);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_toggle_fullscreen(move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<MainVM>().invoke_toggle_fullscreen();
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_exit_fullscreen(move || {
            if let Some(ui) = weak.upgrade() {
                if ui.global::<MainVM>().get_is_fullscreen() {
                    ui.global::<MainVM>().invoke_toggle_fullscreen();
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        ovm.on_dragging_changed(move |dragging| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<PlayerVM>().set_dragging(dragging);
            }
        });
    }
}
/// The clip list of the controls (fullscreen), the first time.
fn fill_sidebar(ovm: &PlayerOverlayVM, ctx: &Rc<AppCtx>) {
    // Sync initial sidebar items to the overlay.
    let clips = ctx.clips();
    let (seconds, bytes) = sidebar_totals(&clips);
    ovm.set_total_duration(format_total_duration(seconds).into());
    ovm.set_total_size(
        if bytes >= 1_073_741_824 {
            format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
        } else {
            format!("{:.0} MB", bytes as f64 / 1_048_576.0)
        }
        .into(),
    );
    ovm.set_clips(Rc::new(slint::VecModel::from(build_player_clips(&clips))).into());
}
