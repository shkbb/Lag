//! Several screens in one video: the rows, the layout's editor and what each of its controls changes. Where the
//! screens go is decided in `lag_core::screens`, for the editor and for the recorder alike.

use super::*;
use crate::{ScreenBoxData, SettingsRowData};
use lag_core::{
    hardware::{screens_of, MonitorInfo},
    screens::{self, arrange, Edges, Layout, Picture, Screen},
    settings::SettingsData,
};
use slint::Model;

/// The picture's own shape: width by height; 0 = as the screens stand on the desk.
const ASPECTS: [(&str, f64); 7] = [
    ("", 0.),
    ("16:9", 16. / 9.),
    ("21:9", 21. / 9.),
    ("32:9", 32. / 9.),
    ("4:3", 4. / 3.),
    ("1:1", 1.),
    ("9:16", 9. / 16.),
];

/// A box of the layout under the mouse.
pub(super) struct Drag {
    index: usize,
    /// The settings as they were when it was grabbed; None: it has not moved yet.
    from: Option<SettingsData>,
}

/// Whether there is anything to put together.
pub(super) fn is_offered(h: &Hardware) -> bool {
    h.monitors.len() > 1
}
/// The desktop asks which screens to record (Wayland): they cannot be left out here.
fn desktop_chooses() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}
pub(super) fn picture(monitors: &[MonitorInfo], s: &SettingsData) -> Option<Picture> {
    arrange(&screens_of(monitors), &s.screen_choice()?)
}
/// Refresh rate and height of what is recorded: they give the frame rates and the resolutions to choose from.
pub(super) fn recorded(monitors: &[MonitorInfo], s: &SettingsData) -> Option<(i32, i32)> {
    if let Some(picture) = picture(monitors, s) {
        let fastest = picture.parts.iter().map(|p| monitors[p.screen].refresh_rate).max()?;
        return Some((fastest as i32, picture.height as i32));
    }
    monitors.get(monitor_index(monitors, s)).map(|m| (m.refresh_rate as i32, m.height as i32))
}

pub(super) fn rows(h: &Hardware, s: &SettingsData) -> Vec<SettingsRowData> {
    if !is_offered(h) {
        return Vec::new();
    }
    let mut on = toggle("multi-screen", "Screens_Title", "Screens_Desc", s.multi_screen);
    if desktop_chooses() {
        on.description = "Screens_DescWayland".into();
    }
    let choice_now = s.saved_screen_choice();
    let names = Layout::ALL.map(Layout::label);
    let selected = Layout::ALL.iter().position(|l| *l == choice_now.layout).unwrap_or(0);
    let mut layout = choice("screen-layout", "Screens_Layout", 0, simple_options(&names), selected);
    layout.visible = s.multi_screen;
    let shapes = ASPECTS.iter().map(|(name, _)| (if name.is_empty() { tr("Option_Auto") } else { (*name).into() }, 0));
    let nearest = ASPECTS.iter().position(|(_, a)| (a - choice_now.aspect).abs() < 0.01).unwrap_or(0);
    let mut aspect = choice("screen-aspect", "Screens_Aspect", 0, shapes.collect(), nearest);
    aspect.visible = s.multi_screen && choice_now.layout == Layout::Custom;
    let mut stage = row("screens-stage", "", 22);
    stage.visible = s.multi_screen;
    stage.divider = false;
    // under the stage: it comes with the first drag, and the stage must not move from under the mouse
    vec![on, layout, stage, aspect]
}

fn number(screen: &MonitorInfo) -> String {
    screen.device_name.strip_prefix(r"\\.\DISPLAY").unwrap_or(&screen.device_name).to_owned()
}
impl State {
    fn screens(&self) -> Vec<Screen> {
        self.hardware.as_ref().map(|h| screens_of(&h.monitors)).unwrap_or_default()
    }
    pub(super) fn show_screens(&self, ui: &AppWindow) {
        let vm = ui.global::<SettingsVM>();
        let Some(h) = &self.hardware else { return };
        let Some(picture) = picture(&h.monitors, &self.settings) else {
            vm.set_screen_boxes(model(Vec::new()));
            return;
        };
        let (w, h_) = (picture.width as f32, picture.height as f32);
        let boxes: Vec<_> = picture
            .parts
            .iter()
            .map(|p| {
                let m = &h.monitors[p.screen];
                let [x, y, pw, ph] = p.area.map(|v| v as f32);
                ScreenBoxData {
                    name: number(m).into(),
                    size: format!("{}×{}", m.width, m.height).into(),
                    x: x / w,
                    y: y / h_,
                    width: pw / w,
                    height: ph / h_,
                    shown: true,
                }
            })
            .collect();
        // the boxes stay the same objects while one of them is dragged
        let old = vm.get_screen_boxes();
        if old.row_count() == boxes.len() {
            for (i, b) in boxes.into_iter().enumerate() {
                if old.row_data(i).as_ref() != Some(&b) {
                    old.set_row_data(i, b);
                }
            }
        } else {
            vm.set_screen_boxes(model(boxes));
        }
        vm.set_screens_aspect(w / h_);
        vm.set_screen_selected(self.screen_selected.map_or(-1, |i| i as i32));
        let shown = |i: usize| picture.parts.iter().any(|p| p.screen == i);
        let all = h.monitors.iter().enumerate().map(|(i, m)| ScreenBoxData {
            name: number(m).into(),
            size: format!("{}×{}", m.width, m.height).into(),
            shown: shown(i),
            ..Default::default()
        });
        vm.set_screens_all(model(if desktop_chooses() { Vec::new() } else { all.collect() }));
        // H.264 on a graphics card ends there; without a choice of the user's Lag takes HEVC for more
        let longest = if text(&self.settings.codec_name) == "h264" { 4096 } else { 8192 };
        let (vw, vh) = screens::video_size(&picture, self.settings.output_resolution_height, longest);
        vm.set_screens_size(i18n::format("Screens_Size", &[&format!("{vw}×{vh}")]).unwrap_or_default().into());
        vm.set_screens_custom(self.settings.saved_screen_choice().layout == Layout::Custom);
    }
    /// What is shown now becomes the user's own layout, to change it further.
    fn make_custom(&mut self) {
        let screens = self.screens();
        let choice = self.settings.saved_screen_choice();
        if choice.layout == Layout::Custom && !choice.places.is_empty() {
            return;
        }
        let Some(picture) = arrange(&screens, &choice) else { return };
        let s = &mut self.settings;
        s.screen_places = Some(screens::places_of(&picture, &screens));
        s.screen_aspect = picture.width as f64 / picture.height as f64;
        s.screen_layout = Some(Layout::Custom.key().into());
    }
    /// The place in the settings of the box `index` on the stage.
    fn place_of(&self, index: usize) -> Option<usize> {
        let screens = self.screens();
        let choice = self.settings.saved_screen_choice();
        let screen = arrange(&screens, &choice)?.parts.get(index)?.screen;
        choice.places.iter().position(|p| p.id == screens[screen].id)
    }
    pub(super) fn grab_screen(&mut self, index: usize) {
        self.screen_selected = Some(index);
        self.screen_drag = Some(Drag { index, from: None });
    }
    /// `edges`: 1 left, 2 right, 4 top, 8 bottom.
    pub(super) fn drag_screen(&mut self, edges: i32, dx: f64, dy: f64) {
        let Some(mut drag) = self.screen_drag.take() else { return };
        if drag.from.is_none() {
            if dx.abs().max(dy.abs()) < 0.004 {
                self.screen_drag = Some(drag);
                return;
            }
            drag.from = Some(self.settings.clone());
            self.make_custom();
            self.screen_before = Some(self.settings.clone());
        }
        if let Some(from) = self.screen_before.clone() {
            let screens = self.screens();
            self.settings = from;
            if let Some(at) = self.place_of(drag.index) {
                let mut places = self.settings.screen_places.clone().unwrap_or_default();
                let edges =
                    Edges { left: edges & 1 != 0, right: edges & 2 != 0, top: edges & 4 != 0, bottom: edges & 8 != 0 };
                let aspect = arrange(&screens, &self.settings.saved_screen_choice())
                    .map_or(16. / 9., |p| p.width as f64 / p.height as f64);
                places[at] = screens::dragged(&places, at, &screens, aspect, edges, (dx, dy));
                self.settings.screen_places = Some(places);
            }
        }
        self.screen_drag = Some(drag);
    }
    /// The settings from before the drag, if something moved: what is on the page now is to be saved over them.
    pub(super) fn drop_screen(&mut self) -> Option<SettingsData> {
        self.screen_before = None;
        let before = self.screen_drag.take()?.from?;
        Some(std::mem::replace(&mut self.settings, before))
    }
    pub(super) fn screen_action(&mut self, id: &str) {
        match id {
            "screens-reset" => {
                self.settings.screen_layout = Some(Layout::Desk.key().into());
                self.settings.screen_places = None;
                self.settings.screen_aspect = 0.;
                self.screen_selected = None;
            }
            "screens-front" | "screens-fill" => {
                let Some(selected) = self.screen_selected else { return };
                self.make_custom();
                let Some(at) = self.place_of(selected) else { return };
                let screens = self.screens();
                let choice = self.settings.saved_screen_choice();
                let mut places = choice.places.clone();
                let mut place = places.remove(at);
                if id == "screens-front" {
                    places.push(place);
                    self.screen_selected = arrange(&screens, &choice).map(|p| p.parts.len() - 1);
                } else {
                    let aspect = arrange(&screens, &choice).map_or(16. / 9., |p| p.width as f64 / p.height as f64);
                    place = screens::filling(&place, &screens, aspect);
                    // behind the others, or nobody would see them
                    places.insert(0, place);
                    self.screen_selected = Some(0);
                }
                self.settings.screen_places = Some(places);
            }
            _ => {
                let Some(index) = id.strip_prefix("screens-use:").and_then(|i| i.parse::<usize>().ok()) else { return };
                self.use_screen(index);
            }
        }
    }
    /// Takes a screen into the video or leaves it out; the last one stays.
    fn use_screen(&mut self, index: usize) {
        let screens = self.screens();
        let Some(screen) = screens.get(index) else { return };
        let mut choice = self.settings.saved_screen_choice();
        let shown =
            |c: &screens::Choice| arrange(&screens, c).is_some_and(|p| p.parts.iter().any(|p| p.screen == index));
        self.screen_selected = None;
        if shown(&choice) {
            choice.left_out.push(screen.id.clone());
            if arrange(&screens, &choice).is_none_or(|p| p.parts.is_empty()) {
                return;
            }
        } else {
            choice.left_out.retain(|id| *id != screen.id);
            if choice.layout == Layout::Custom && !choice.places.iter().any(|p| p.id == screen.id) {
                let aspect = arrange(&screens, &choice).map_or(16. / 9., |p| p.width as f64 / p.height as f64);
                choice.places.push(screens::small(screen, aspect));
            }
        }
        let known = |id: &String| screens.iter().any(|s| s.id == *id);
        choice.left_out.retain(known);
        self.settings.screens_left_out = Some(choice.left_out).filter(|l| !l.is_empty());
        if choice.layout == Layout::Custom {
            self.settings.screen_places = Some(choice.places);
        }
    }
    pub(super) fn choose_screens(&mut self, id: &str, index: usize) {
        self.screen_selected = None;
        if id == "screen-layout" {
            let Some(layout) = Layout::ALL.get(index) else { return };
            if *layout == Layout::Custom {
                // it begins with the user's last one, or with what is shown now
                if self.settings.screen_places.as_ref().is_some_and(|p| !p.is_empty()) {
                    self.settings.screen_layout = Some(layout.key().into());
                } else {
                    self.make_custom();
                }
            } else {
                self.settings.screen_layout = Some(layout.key().into());
            }
            return;
        }
        let Some((_, aspect)) = ASPECTS.get(index) else { return };
        let screens = self.screens();
        let mut choice = self.settings.saved_screen_choice();
        let Some(before) = arrange(&screens, &choice) else { return };
        choice.layout = Layout::Desk;
        let desk = arrange(&screens, &choice).map_or(16. / 9., |p| p.width as f64 / p.height as f64);
        let (from, to) = (before.width as f64 / before.height as f64, if *aspect > 0. { *aspect } else { desk });
        self.settings.screen_places = Some(screens::reshaped(&choice.places, from, to));
        self.settings.screen_aspect = *aspect;
    }
}
