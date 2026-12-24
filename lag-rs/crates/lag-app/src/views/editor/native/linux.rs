//! `native.rs` on Linux: mpv draws into the stage of the page.
use super::{super::model::EditModel, video_rect_in_stage};
use crate::{
    shell::nofocus,
    views::video::{self, Output},
    AppWindow, ComponentHandle, MainVM, Page,
};
use std::rc::Rc;

pub(crate) const NATIVE: bool = false;
/// Nothing lies above the window that would have to follow it.
pub(crate) fn set_resync(_: Option<Rc<dyn Fn()>>) {}

pub struct EditorHost;
impl EditorHost {
    /// `Ok(None)`: the main window has no native window yet (or never, in headless checks).
    pub fn new(ui: &AppWindow) -> Result<Option<Self>, String> {
        Ok((nofocus::handle(ui.window()) != 0).then_some(Self))
    }
    pub fn wid(&self) -> isize {
        Output::Editor as isize
    }
    /// `stage` = the stage rect in the window (logical px).
    pub fn sync(&self, ui: &AppWindow, model: &EditModel, stage: (f32, f32, f32, f32), video_ready: bool) {
        let shown = ui.global::<MainVM>().get_current_page() == Page::Editor && model.current_clip_path.is_some();
        let (_, _, width, height) = video_rect_in_stage(model, stage.2, stage.3);
        let scale = ui.window().scale_factor();
        let px = |v: f32| (v * scale).round().max(0.0) as u32;
        video::set_size(ui, Output::Editor, if shown { (px(width), px(height)) } else { (0, 0) });
        video::show(Output::Editor, video_ready);
    }
}
