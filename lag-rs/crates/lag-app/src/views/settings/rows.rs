//! Builders for the settings rows (`SettingsRowData`) and small display helpers.

use super::*;
use crate::{ComboBoxItemData, SegmentedOption, SettingsRowData};
use slint::{ModelRc, VecModel};
use std::rc::Rc;

pub(super) fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

pub(super) fn text(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("")
}

pub(super) fn row(id: &str, label: &str, kind: i32) -> SettingsRowData {
    SettingsRowData {
        id: id.into(),
        label: label.into(),
        kind,
        enabled: true,
        visible: true,
        divider: true,
        maximum: 100.,
        ..Default::default()
    }
}
pub(super) fn choice(
    id: &str,
    label: &str,
    kind: i32,
    options: Vec<(String, i32)>,
    selected: usize,
) -> SettingsRowData {
    let mut r = row(id, label, kind);
    r.selected = selected as i32;
    r.options = model(options.iter().map(|(t, tier)| ComboBoxItemData { text: t.into(), tier: *tier }).collect());
    r.segments = model(options.into_iter().map(|(t, tier)| SegmentedOption { text: t.into(), tier }).collect());
    r
}
pub(super) fn simple_options(items: &[&str]) -> Vec<(String, i32)> {
    items.iter().map(|s| (tr(s), 0)).collect()
}
pub(super) fn toggle(id: &str, label: &str, desc: &str, checked: bool) -> SettingsRowData {
    let mut r = row(id, label, 2);
    r.checked = checked;
    r.description = desc.into();
    r
}
/// HDR follows the system's own switch; its description says what comes of it right now.
pub(super) fn hdr_row(s: &lag_core::settings::SettingsData) -> SettingsRowData {
    let wanted = s.is_hdr_wanted();
    let mut r = choice("hdr", "Settings_Hdr", 1, simple_options(&["Option_Auto", "Cli_Off"]), usize::from(!wanted));
    r.description = if !wanted {
        "Settings_Hdr_Desc"
    } else if !lag_capture::hdr::is_on() {
        "Hdr_SystemOff"
    } else if s.codec_name.as_deref() == Some("h264") {
        "Hdr_Codec"
    } else if lag_capture::hdr::is_refused() {
        "Hdr_Card"
    } else {
        "Hdr_On"
    }
    .into();
    // the desktops of Linux hand over ordinary pictures only
    r.visible = cfg!(windows);
    r
}
/// The user's own numbers (lag_service::stats). Numbers that are still nothing have no row.
pub(super) fn stats_rows(s: &lag_core::settings::SettingsData, erase_asked: bool) -> Vec<SettingsRowData> {
    let mut rows = vec![toggle("usage-statistics", "Stats_Keep", "Stats_Keep_Desc", s.usage_statistics)];
    let numbers = lag_service::stats::lines(&lag_service::stats::current());
    let any = !numbers.is_empty();
    rows.extend(numbers.into_iter().map(|(label, value)| {
        let mut r = row(label, label, 16);
        r.display = value.into();
        r
    }));
    if any {
        let mut erase = row("erase-stats", "Stats_Erase", 21);
        erase.description = "Stats_Erase_Desc".into();
        erase.checked = erase_asked;
        erase.display = tr(if erase_asked { "Stats_Erase_Sure" } else { "Stats_Erase_Button" }).into();
        rows.push(erase);
    }
    rows
}
/// PNG bytes (lag_audio icon extractor, 32x32 RGBA) -> slint image.
pub(super) fn decode_icon(png: &[u8]) -> Option<slint::Image> {
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(img.as_raw(), w, h);
    Some(slint::Image::from_rgba8(buf))
}
pub(super) fn volume(id: &str, label: &str, enabled: bool, value: i32, max: i32) -> SettingsRowData {
    let mut r = row(id, label, 4);
    r.checked = enabled;
    r.value = value as f32;
    r.maximum = max as f32;
    r.divider = false;
    r
}
pub(super) fn pos<T: PartialEq>(values: &[T], value: &T) -> usize {
    values.iter().position(|v| v == value).unwrap_or(0)
}
pub(super) fn hotkey_row(id: &str, label: &str, key: &Option<String>, mods: &Option<String>) -> SettingsRowData {
    let mut r = row(id, label, 3);
    let display = hotkey_display(key, mods);
    r.parts = model(display.split(" + ").map(Into::into).collect());
    r.display = display.into();
    r
}
pub(super) fn hotkey_display(key: &Option<String>, mods: &Option<String>) -> String {
    let k = text(key);
    if k.is_empty() || k == "VcUndefined" {
        return "—".into();
    }
    let m = text(mods);
    let mut parts = Vec::new();
    for (s, label) in [("Ctrl", "Ctrl"), ("Control", "Ctrl"), ("Alt", "Alt"), ("Shift", "Shift")] {
        if m.contains(s) && !parts.contains(&label) {
            parts.push(label);
        }
    }
    parts.push(k.strip_prefix("Vc").unwrap_or(k));
    parts.join(" + ")
}
