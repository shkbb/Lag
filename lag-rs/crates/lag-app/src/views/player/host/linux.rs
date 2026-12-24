//! `host.rs` on Linux: mpv draws into the page itself (`views/video.rs`), the controls are part of the page. A desktop
//! may refuse a program to place windows, so nothing is laid over the main window here.
use super::*;
use crate::{
    shell::nofocus,
    views::video::{self, Output},
};
use std::cell::Cell;

pub(in crate::views::player) struct NativeHost {
    shown: Cell<bool>,
    cursor_hidden: Cell<bool>,
    /// The video in physical pixels of the window: x, y, width, height.
    area: Cell<(i32, i32, i32, i32)>,
}
impl NativeHost {
    /// `Ok(None)`: the main window has no native window yet (or never, in headless checks).
    pub(in crate::views::player) fn new(ui: &AppWindow, ctx: &Rc<AppCtx>) -> Result<Option<Self>, lag_player::Error> {
        if nofocus::handle(ui.window()) == 0 {
            return Ok(None);
        }
        let ovm = ui.global::<PlayerOverlayVM>();
        wire_controls(ui, &ovm);
        fill_sidebar(&ovm, ctx);
        ui.global::<PlayerVM>().set_in_scene(true);
        Ok(Some(Self { shown: Cell::new(false), cursor_hidden: Cell::new(false), area: Cell::new((0, 0, 0, 0)) }))
    }
    pub(in crate::views::player) fn controls<'a>(&'a self, ui: &'a AppWindow) -> PlayerOverlayVM<'a> {
        ui.global::<PlayerOverlayVM>()
    }
    pub(in crate::views::player) fn wid(&self) -> isize {
        Output::Player as isize
    }
    pub(in crate::views::player) fn video_visible(&self) -> bool {
        self.shown.get()
    }
    /// The controls live in the page: they wake by themselves.
    pub(in crate::views::player) fn wake(&self) {}
    pub(in crate::views::player) fn follow_settings(&self, _ui: &AppWindow, _theme: &str) {}
    /// Slint gives a window its cursor only while the mouse moves: hiding a still one is asked of the window itself.
    pub(in crate::views::player) fn follow_pointer(&self, ui: &AppWindow, playing: bool, pinned: bool) {
        let over = nofocus::pointer_in(ui.window()).is_some_and(|at| self.contains(at));
        let hide = playing && !pinned && over && self.controls(ui).get_cursor_idle();
        if self.cursor_hidden.replace(hide) != hide {
            nofocus::show_cursor(ui.window(), !hide);
        }
    }
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        let (left, top, width, height) = self.area.get();
        (left..left + width).contains(&x) && (top..top + height).contains(&y)
    }
    pub(in crate::views::player) fn sync(
        &self,
        ui: &AppWindow,
        logical_rect: (f32, f32, f32, f32),
        fs_transition: bool,
        video_ready: bool,
    ) {
        let (vm, window) = (ui.global::<PlayerVM>(), ui.window());
        let (x, y, w, h) = logical_rect;
        let area = logical_to_physical_rect(x, y, w, h, window.scale_factor(), 0.0);
        let page_is_player = ui.global::<MainVM>().get_current_page() == Page::Player;
        let vis = SurfaceVisibility {
            page_is_player,
            window_visible: window.is_visible(),
            window_minimized: window.is_minimized(),
            fs_transition,
            has_clip: vm.get_has_clip(),
            is_image: vm.get_is_image(),
            video_ready,
            width_px: area.2,
            height_px: area.3,
        };
        if !fs_transition {
            self.area.set(area);
            // sized before the first frame too: it is drawn at once in its final size
            let size = if page_is_player { (area.2.max(0) as u32, area.3.max(0) as u32) } else { (0, 0) };
            video::set_size(ui, Output::Player, size);
        }
        self.shown.set(vis.show_native());
        vm.set_frame_visible(vis.show_native());
        if !page_is_player && self.cursor_hidden.replace(false) {
            nofocus::show_cursor(window, true);
        }
    }
    /// The mouse left the video without a word to the controls: they hide.
    pub(in crate::views::player) fn check_cursor_auto_hide(&self, ui: &AppWindow, pinned: bool) {
        let ovm = self.controls(ui);
        if pinned || (!ovm.get_controls() && !ovm.get_sidebar()) || SCRIPTED_INPUT.with(Cell::get) {
            return;
        }
        if nofocus::pointer_in(ui.window()).is_some_and(|at| !self.contains(at)) {
            ovm.set_controls(false);
            ovm.set_sidebar(false);
        }
    }
}
