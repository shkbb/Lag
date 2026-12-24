//! `%AppData%\Lag\settings.json` — byte-compatible with the C# `SettingsData`
//! (`InstantReplay/ViewModels/SettingsViewModel.cs:2071-2207`, spec: `docs/spec/settings.md` §5.1).
//!
//! Compatibility rules mirrored from System.Text.Json defaults as used by the C# app:
//! * exact PascalCase keys, case-SENSITIVE on read, declaration order on write;
//! * missing key → C# initializer default; explicit `null` on a string → `None` (C# null);
//! * unknown keys are ignored on read and dropped on write;
//! * output: 2-space indent, CRLF line breaks (the file is written on Windows by `File.WriteAllText`),
//!   no BOM, no trailing newline, non-ASCII and HTML-sensitive characters escaped as `\uXXXX` (uppercase hex),
//!   integral doubles written without a fraction (`1`, not `1.0`).
//!
//! Load-time clamping/migration (BufferMinutes → BufferSeconds, MonitorDeviceName fallback, …) is NOT done
//! here: it belongs to the settings view-model, exactly like in C#. This type is the raw on-disk record.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

macro_rules! str_default {
    ($($fn_name:ident = $val:expr;)*) => { $(fn $fn_name() -> Option<String> { s($val) })* };
}
str_default! {
    d_empty = "";
    d_vcf10 = "VcF10";
    d_vcf9 = "VcF9";
    d_vcf8 = "VcF8";
    d_vcf7 = "VcF7";
    d_leftalt = "LeftAlt";
    d_ffmpeg = "ffmpeg";
    d_en = "en";
    d_dark = "dark";
    d_all = "all";
    d_vcv = "VcV";
    d_mp4 = "mp4";
}
fn d_apps() -> Option<Vec<AppAudioSetting>> {
    Some(Vec::new())
}

/// One per-application audio rule (`AppAudioSetting`, SettingsViewModel.cs:2209-2214).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AppAudioSetting {
    #[serde(default = "d_empty")]
    pub exe: Option<String>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "d_100")]
    pub volume: i32,
}

impl Default for AppAudioSetting {
    fn default() -> Self {
        Self { exe: s(""), enabled: false, volume: 100 }
    }
}

fn d_100() -> i32 {
    100
}
fn d_5() -> i32 {
    5
}
fn d_30() -> i32 {
    30
}
fn d_50() -> i32 {
    50
}
fn d_8() -> i32 {
    8
}
fn d_1() -> i32 {
    1
}
fn d_m1() -> i32 {
    -1
}
fn d_true() -> bool {
    true
}
fn d_097() -> f64 {
    0.97
}
fn d_095() -> f64 {
    0.95
}
fn d_024() -> f64 {
    0.24
}
fn d_003() -> f64 {
    0.03
}
fn d_020() -> f64 {
    0.20
}
fn d_05() -> f64 {
    0.5
}
fn d_002() -> f64 {
    0.02
}
fn d_0045() -> f64 {
    0.045
}

/// Raw on-disk settings record. Field order == C# declaration order == JSON key order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SettingsData {
    #[serde(default)]
    pub buffer_seconds: i32,
    #[serde(default = "d_5")]
    pub buffer_minutes: i32,
    #[serde(default)]
    pub monitor_index: i32,
    #[serde(default = "d_vcf10")]
    pub hotkey_key: Option<String>,
    #[serde(default = "d_leftalt")]
    pub hotkey_modifiers: Option<String>,
    #[serde(default = "d_vcf9")]
    pub screenshot_key: Option<String>,
    #[serde(default = "d_leftalt")]
    pub screenshot_modifiers: Option<String>,
    #[serde(default = "d_vcf8")]
    pub pause_key: Option<String>,
    #[serde(default = "d_leftalt")]
    pub pause_modifiers: Option<String>,
    #[serde(default = "d_vcf7")]
    pub record_key: Option<String>,
    #[serde(default = "d_leftalt")]
    pub record_modifiers: Option<String>,
    #[serde(rename = "FFmpegPath", default = "d_ffmpeg")]
    pub ffmpeg_path: Option<String>,
    #[serde(default = "d_empty")]
    pub library_path: Option<String>,
    #[serde(default = "d_30")]
    pub frame_rate: i32,
    #[serde(default = "d_empty")]
    pub monitor_device_name: Option<String>,
    #[serde(default = "d_empty")]
    pub monitor_stable_id: Option<String>,
    #[serde(default)]
    pub overlay_enabled: bool,
    #[serde(default = "d_empty")]
    pub webcam_device_id: Option<String>,
    #[serde(default = "d_true")]
    pub webcam_shown: bool,
    #[serde(default = "d_097", rename = "WebcamX")]
    pub webcam_x: f64,
    #[serde(default = "d_095", rename = "WebcamY")]
    pub webcam_y: f64,
    #[serde(default = "d_024")]
    pub webcam_scale: f64,
    #[serde(default)]
    pub keys_shown: bool,
    #[serde(default = "d_003", rename = "KeysX")]
    pub keys_x: f64,
    #[serde(default = "d_095", rename = "KeysY")]
    pub keys_y: f64,
    #[serde(default = "d_020")]
    pub keys_scale: f64,
    #[serde(default)]
    pub stats_shown: bool,
    #[serde(default = "d_05", rename = "StatsX")]
    pub stats_x: f64,
    #[serde(default = "d_002", rename = "StatsY")]
    pub stats_y: f64,
    #[serde(default = "d_0045")]
    pub stats_scale: f64,
    #[serde(default = "d_1")]
    pub stats_detail: i32,
    #[serde(default = "d_empty")]
    pub microphone_id: Option<String>,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub auto_start_recording: bool,
    #[serde(default)]
    pub start_minimized: bool,
    #[serde(default = "d_true")]
    pub disable_game_mode: bool,
    #[serde(default)]
    pub game_capture_enabled: bool,
    #[serde(default = "d_en")]
    pub language: Option<String>,
    #[serde(default = "d_dark")]
    pub theme: Option<String>,
    #[serde(default = "d_100")]
    pub mic_volume: i32,
    #[serde(default)]
    pub output_resolution_height: i32,
    #[serde(default = "d_empty")]
    pub codec_name: Option<String>,
    #[serde(default)]
    pub auto_cleanup_enabled: bool,
    #[serde(default = "d_50")]
    pub max_library_size_gb: i32,
    #[serde(default = "d_m1")]
    pub bitrate_kbps: i32,
    #[serde(default = "d_m1")]
    pub gpu_index: i32,
    #[serde(default = "d_all")]
    pub audio_capture_mode: Option<String>,
    #[serde(default)]
    pub audio_mode_by_target: bool,
    #[serde(default = "d_empty")]
    pub system_audio_device_id: Option<String>,
    #[serde(default = "d_apps")]
    pub audio_apps: Option<Vec<AppAudioSetting>>,
    #[serde(default)]
    pub ptt_enabled: bool,
    #[serde(default = "d_vcv")]
    pub ptt_key: Option<String>,
    #[serde(default)]
    pub mic_mono: bool,
    #[serde(default = "d_true")]
    pub system_audio_enabled: bool,
    #[serde(default = "d_100")]
    pub system_audio_volume: i32,
    #[serde(default = "d_true")]
    pub mic_enabled: bool,
    #[serde(default = "d_true")]
    pub game_audio_enabled: bool,
    #[serde(default = "d_100")]
    pub game_audio_volume: i32,
    #[serde(default = "d_true")]
    pub input_sensitivity_auto: bool,
    #[serde(default = "d_8")]
    pub input_sensitivity_threshold: i32,
    #[serde(default)]
    pub noise_suppression: bool,
    #[serde(default)]
    pub separate_audio_tracks: bool,
    #[serde(default = "d_mp4")]
    pub file_format: Option<String>,
    /// NEW in the Rust version (not in C#'s SettingsData): what to record while the game is out of focus.
    /// "game" = keep recording the game window (C# behaviour, default); "desktop" = record the desktop.
    /// Old C# builds ignore the key, so the file stays compatible both ways.
    #[serde(default = "d_game_focus")]
    pub game_focus_mode: Option<String>,
    /// NEW in Rust: player slow motion (< 1x) blends in-between frames (mpv interpolation). Default on.
    #[serde(default = "d_true")]
    pub slowmo_interpolation: bool,
    /// NEW in Rust: webcam overlay mode, index into `presets::WEBCAM_MODES` (0 = Auto).
    #[serde(default)]
    pub webcam_mode: i32,
    /// NEW in Rust: the main window's normal size (logical px, 0 = default) and maximized state, remembered
    /// across hiding to the tray and restarts (owner, 2026-11-18).
    #[serde(default)]
    pub window_width: i32,
    #[serde(default)]
    pub window_height: i32,
    #[serde(default)]
    pub window_maximized: bool,
    /// NEW in Rust 2.0: the GTA VI theme was switched on once (owner, 2026-11-18: "make the GTA theme the
    /// automatic one after the release, people switch back if they want"). Set together with that one-time
    /// switch, so a user who picks another theme keeps it.
    #[serde(default)]
    pub gta_theme_introduced: bool,
    /// NEW in 2.1.2: "System" (follows Windows light / dark) is the main theme now (owner, 2026-11-22: "make GTA
    /// not the main one, System becomes main"). Once: a user on the default or on GTA VI (switched there by 2.0)
    /// goes to System; any later choice sticks.
    #[serde(default)]
    pub system_theme_introduced: bool,
    /// NEW in 2.2: the interface theme (a folder in `%APPDATA%\Lag\themes`, docs/spec/themes.md); None / "lag" =
    /// Lag's own. `theme` above stays the colour variant of Lag's own theme (dark / light / system / winter).
    #[serde(default)]
    pub ui_theme: Option<String>,
    /// NEW in 3.0: the strip of tiles over the game (record, replay, screenshot, microphone, headphones): its hotkey,
    /// and where it was dragged to, as a fraction of the free space of the screen (0 = left / top, 1 = right / bottom).
    #[serde(default = "d_vcf6")]
    pub strip_key: Option<String>,
    #[serde(default = "d_leftalt")]
    pub strip_modifiers: Option<String>,
    #[serde(default = "d_05")]
    pub strip_x: f64,
    #[serde(default = "d_097")]
    pub strip_y: f64,
    /// The strip is off until it is switched on (owner, 2026-12-22); `strip_dim` = the rest of the screen darkens.
    #[serde(default)]
    pub strip_enabled: bool,
    #[serde(default = "d_true")]
    pub strip_dim: bool,
    /// NEW in 3.0 (lag_service::stats): the user's own numbers, only on this PC; and the anonymous telemetry of how many
    /// people use Lag (owner, 2026-12-23: as private as can be, and with a switch that turns all of it off).
    #[serde(default = "d_true")]
    pub usage_statistics: bool,
    #[serde(default = "d_true")]
    pub telemetry: bool,
    /// NEW in 3.0 (`screens`): several screens in one video, and where each of them stands in it.
    #[serde(default)]
    pub multi_screen: bool,
    #[serde(default = "d_desk")]
    pub screen_layout: Option<String>,
    #[serde(default)]
    pub screen_places: Option<Vec<crate::screens::Place>>,
    #[serde(default)]
    pub screen_aspect: f64,
    #[serde(default)]
    pub screens_left_out: Option<Vec<String>>,
    /// NEW in 3.0: "auto" = a screen that shows HDR is recorded in HDR; "off" = never (the user's own choice stays).
    #[serde(default = "d_auto")]
    pub hdr_mode: Option<String>,
}

fn d_auto() -> Option<String> {
    Some("auto".to_owned())
}

fn d_desk() -> Option<String> {
    Some("desk".to_owned())
}

fn d_vcf6() -> Option<String> {
    Some("VcF6".to_owned())
}

fn d_game_focus() -> Option<String> {
    Some("game".to_owned())
}

/// Keys the Rust version adds after the C# ones (written last, in this order).
pub const RUST_ONLY_KEYS: &[&str] = &[
    "GameFocusMode",
    "SlowmoInterpolation",
    "WebcamMode",
    "WindowWidth",
    "WindowHeight",
    "WindowMaximized",
    "GtaThemeIntroduced",
    "SystemThemeIntroduced",
    "UiTheme",
    "StripKey",
    "StripModifiers",
    "StripX",
    "StripY",
    "StripEnabled",
    "StripDim",
    "UsageStatistics",
    "Telemetry",
    "MultiScreen",
    "ScreenLayout",
    "ScreenPlaces",
    "ScreenAspect",
    "ScreensLeftOut",
    "HdrMode",
];

impl Default for SettingsData {
    fn default() -> Self {
        // An empty JSON object yields exactly the C# initializer defaults.
        serde_json::from_str("{}").expect("defaults")
    }
}

/// `%AppData%\Lag\settings.json` (SettingsViewModel.cs:21-23).
pub fn default_path() -> Option<PathBuf> {
    dirs_roaming_appdata().map(|d| d.join("Lag").join("settings.json"))
}

fn dirs_roaming_appdata() -> Option<PathBuf> {
    crate::hardware::config_dir()
}

/// The last day of the winter theme (owner: about 10 January). From the next day it is not offered any more.
const WINTER_ENDS: (i32, u32, u32) = (2027, 1, 10);
fn winter_is_over(day: chrono::NaiveDate) -> bool {
    use chrono::Datelike;
    (day.year(), day.month(), day.day()) > WINTER_ENDS
}
/// The colour themes to choose from, in the settings' order. The same for as long as Lag runs.
pub fn color_themes() -> &'static [&'static str] {
    static OVER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    themes_of(*OVER.get_or_init(|| winter_is_over(chrono::Local::now().date_naive())))
}
fn themes_of(winter_over: bool) -> &'static [&'static str] {
    if winter_over {
        &["light", "dark", "system"]
    } else {
        &["light", "dark", "system", "winter"]
    }
}

impl SettingsData {
    /// Whoever had a seasonal theme that is over (GTA VI, later winter) gets "System", the main one. Returns whether it
    /// changed anything.
    pub fn retire_themes(&mut self) -> bool {
        self.keep_theme_of(color_themes())
    }
    fn keep_theme_of(&mut self, there_are: &[&str]) -> bool {
        let over = matches!(self.theme.as_deref(), Some(t @ ("neon" | "winter")) if !there_are.contains(&t));
        if over {
            self.theme = Some("system".to_owned());
        }
        over
    }

    /// One time only (2.1.2): "System" becomes the theme for new users and for users on GTA VI (which 2.0 switched
    /// everyone to); a user on Dark or Light keeps it. `fresh` = no settings file yet (the defaults say "dark", as in
    /// C#). Returns whether it changed anything.
    pub fn introduce_system_theme(&mut self, fresh: bool) -> bool {
        if self.system_theme_introduced {
            return false;
        }
        self.system_theme_introduced = true;
        // 2.0's one-time GTA switch is over for good
        self.gta_theme_introduced = true;
        if fresh || matches!(self.theme.as_deref(), None | Some("") | Some("neon")) {
            self.theme = Some("system".to_owned());
        }
        true
    }

    /// Several screens in one video, if that is switched on.
    /// Whether HDR screens are recorded in HDR: always, unless the user turned it off.
    pub fn is_hdr_wanted(&self) -> bool {
        self.hdr_mode.as_deref() != Some("off")
    }
    pub fn screen_choice(&self) -> Option<crate::screens::Choice> {
        self.multi_screen.then(|| self.saved_screen_choice())
    }
    pub fn saved_screen_choice(&self) -> crate::screens::Choice {
        crate::screens::Choice {
            layout: crate::screens::Layout::from_key(self.screen_layout.as_deref().unwrap_or_default()),
            places: self.screen_places.clone().unwrap_or_default(),
            aspect: self.screen_aspect,
            left_out: self.screens_left_out.clone().unwrap_or_default(),
        }
    }

    /// Parses settings text the way System.Text.Json does (tolerates a UTF-8 BOM).
    pub fn from_json(text: &str) -> serde_json::Result<Self> {
        serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
    }

    /// Serialises exactly like `JsonSerializer.Serialize(settings, new { WriteIndented = true })`
    /// written by `File.WriteAllText` on Windows.
    pub fn to_json(&self) -> String {
        crate::netjson::to_string(self).expect("settings serialise")
    }

    /// Reads the file; a missing file is `Ok(None)` (C# keeps view-model defaults then).
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match std::fs::read_to_string(path) {
            Ok(t) => Self::from_json(&t).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes the file. Unlike C#'s plain `File.WriteAllText`, goes through a temp file + rename so a crash
    /// mid-write cannot leave a truncated settings.json (output bytes are identical).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_csharp_initializers() {
        let d = SettingsData::default();
        assert_eq!(d.buffer_seconds, 0);
        assert_eq!(d.buffer_minutes, 5);
        assert_eq!(d.hotkey_key.as_deref(), Some("VcF10"));
        assert_eq!(d.frame_rate, 30);
        assert!(d.webcam_shown);
        assert_eq!(d.webcam_x, 0.97);
        assert_eq!(d.stats_scale, 0.045);
        assert_eq!(d.bitrate_kbps, -1);
        assert_eq!(d.gpu_index, -1);
        assert_eq!(d.ptt_key.as_deref(), Some("VcV"));
        assert_eq!(d.file_format.as_deref(), Some("mp4"));
        assert_eq!(d.game_focus_mode.as_deref(), Some("game"));
        assert_eq!(d.library_path.as_deref(), Some(""));
        assert_eq!(d.audio_apps.as_deref(), Some(&[][..]));
    }

    #[test]
    fn null_string_is_none_like_csharp() {
        let d = SettingsData::from_json(r#"{"LibraryPath": null}"#).unwrap();
        assert_eq!(d.library_path, None);
        assert!(d.to_json().contains("\"LibraryPath\": null"));
    }

    #[test]
    fn keys_are_case_sensitive() {
        let d = SettingsData::from_json(r#"{"framerate": 144}"#).unwrap();
        assert_eq!(d.frame_rate, 30);
    }

    #[test]
    fn escaping_and_numbers_match_system_text_json() {
        let d = SettingsData {
            library_path: s("E:\\Мої кліпи & <x>\\"),
            keys_x: 0.0,
            keys_y: 1.0,
            webcam_scale: 0.19130434782608696,
            ..Default::default()
        };
        let j = d.to_json();
        assert!(
            j.contains(
                r#""LibraryPath": "E:\\\u041C\u043E\u0457 \u043A\u043B\u0456\u043F\u0438 \u0026 \u003Cx\u003E\\""#
            ),
            "{j}"
        );
        assert!(j.contains("\"KeysX\": 0,\r\n"));
        assert!(j.contains("\"KeysY\": 1,\r\n"));
        assert!(j.contains("\"WebcamScale\": 0.19130434782608696,"));
        assert!(j.starts_with("{\r\n  \"BufferSeconds\": 0,\r\n"));
        assert!(j.ends_with("\"FileFormat\": \"mp4\",\r\n  \"GameFocusMode\": \"game\",\r\n  \"SlowmoInterpolation\": true,\r\n  \"WebcamMode\": 0,\r\n  \"WindowWidth\": 0,\r\n  \"WindowHeight\": 0,\r\n  \"WindowMaximized\": false,\r\n  \"GtaThemeIntroduced\": false,\r\n  \"SystemThemeIntroduced\": false,\r\n  \"UiTheme\": null,\r\n  \"StripKey\": \"VcF6\",\r\n  \"StripModifiers\": \"LeftAlt\",\r\n  \"StripX\": 0.5,\r\n  \"StripY\": 0.97,\r\n  \"StripEnabled\": false,\r\n  \"StripDim\": true,\r\n  \"UsageStatistics\": true,\r\n  \"Telemetry\": true,\r\n  \"MultiScreen\": false,\r\n  \"ScreenLayout\": \"desk\",\r\n  \"ScreenPlaces\": null,\r\n  \"ScreenAspect\": 0,\r\n  \"ScreensLeftOut\": null,\r\n  \"HdrMode\": \"auto\"\r\n}"));
        assert!(j.contains("\"AudioApps\": [],"));
    }

    /// The real acceptance test: the user's own settings.json must round-trip byte-for-byte.
    #[test]
    fn real_settings_file_round_trips_byte_for_byte() {
        let Some(path) = default_path() else { return };
        let Ok(original) = std::fs::read_to_string(&path) else {
            eprintln!("no {path:?}, skipping");
            return;
        };
        let parsed = SettingsData::from_json(&original).expect("parse real settings.json");
        let mut written = parsed.to_json();
        // A file last written by C# lacks the Rust-only keys (appended at the end): everything else must match.
        // last key first: each removal also takes the comma in front of its own line
        for key in RUST_ONLY_KEYS.iter().rev() {
            if !original.contains(&format!("\"{key}\"")) {
                let needle = format!(",\r\n  \"{key}\"");
                let start = written.find(&needle).expect("rust-only key written");
                let after = start + needle.len();
                let end = written[after..].find("\r\n").map_or(written.len(), |e| after + e);
                written.replace_range(start..end, "");
            }
        }
        if written != original {
            let (a, b): (Vec<_>, Vec<_>) = (original.lines().collect(), written.lines().collect());
            for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                if x != y {
                    panic!("first difference at line {}:\n  C#:   {x}\n  Rust: {y}", i + 1);
                }
            }
            panic!("length differs: C# {} lines, Rust {} lines", a.len(), b.len());
        }
    }

    #[test]
    fn system_theme_becomes_main_once_then_left_to_the_user() {
        // new user, and a user 2.0 put on GTA VI: System
        for (json, fresh) in [("{}", true), (r#"{"Theme":"neon","GtaThemeIntroduced":true}"#, false)] {
            let mut s = SettingsData::from_json(json).unwrap();
            assert!(s.introduce_system_theme(fresh));
            assert_eq!(s.theme.as_deref(), Some("system"), "{json}");
        }
        // a user on Dark keeps it
        let mut s = SettingsData::from_json(r#"{"Theme":"dark"}"#).unwrap();
        assert!(s.introduce_system_theme(false));
        assert_eq!(s.theme.as_deref(), Some("dark"));
        // a later choice sticks
        s.theme = Some("light".to_owned());
        let mut again = SettingsData::from_json(&s.to_json()).unwrap();
        assert!(!again.introduce_system_theme(false));
        assert_eq!(again.theme.as_deref(), Some("light"));
    }
    #[test]
    fn seasonal_themes_end() {
        let day = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert!(!winter_is_over(day(2026, 12, 23)) && !winter_is_over(day(2027, 1, 10)));
        assert!(winter_is_over(day(2027, 1, 11)) && winter_is_over(day(2027, 12, 1)));
        for (theme, winter_over, then) in [
            ("winter", false, "winter"),
            ("winter", true, "system"),
            ("neon", false, "system"),
            ("neon", true, "system"),
            ("light", true, "light"),
        ] {
            let mut s = SettingsData { theme: Some(theme.into()), ..Default::default() };
            assert_eq!(s.keep_theme_of(themes_of(winter_over)), theme != then);
            assert_eq!(s.theme.as_deref(), Some(then));
        }
    }
}
