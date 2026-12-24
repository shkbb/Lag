//! The settings of the terminal version: one table for its settings page and for `lag-cli config`. They are the same
//! settings.json as the window version's.
use lag_core::{
    hardware::{self, MicrophoneInfo, MonitorInfo},
    i18n::{self, tr},
    presets,
    settings::{AppAudioSetting, SettingsData},
};
use lag_service::hotkeys;

type S = SettingsData;
/// Where a setting's value is.
#[derive(Clone, Copy)]
pub enum Field {
    Switch(fn(&mut S) -> &mut bool),
    Number(fn(&mut S) -> &mut i32),
    Text(fn(&mut S) -> &mut Option<String>),
    /// The key and what is held with it (None: a key alone).
    Hotkey(fn(&mut S) -> &mut Option<String>, Option<fn(&mut S) -> &mut Option<String>>),
    Monitor,
    Apps,
    /// The terminal version's own theme, not in settings.json.
    Theme,
}
pub struct Item {
    /// The name on the command line.
    pub id: &'static str,
    /// The i18n key of its name.
    pub label: &'static str,
    /// The i18n key of what it does; empty: the name says it.
    pub about: &'static str,
    pub field: Field,
    range: (i32, i32),
}
const fn item(id: &'static str, label: &'static str, field: Field) -> Item {
    Item { id, label, about: "", field, range: (0, 0) }
}
impl Item {
    const fn about(self, about: &'static str) -> Self {
        Self { about, ..self }
    }
    const fn range(self, min: i32, max: i32) -> Self {
        Self { range: (min, max), ..self }
    }
}

use Field::{Apps, Hotkey, Monitor, Number, Switch, Text, Theme};
/// By group: the i18n key of its name and the settings in it.
pub const GROUPS: &[(&str, &[Item])] = &[
    (
        "Settings_Group_Recording",
        &[
            item("buffer", "Settings_BufferLength", Number(|s| &mut s.buffer_seconds)),
            item("display", "Settings_Display", Monitor),
            item("screens", "Screens_Title", Switch(|s| &mut s.multi_screen)).about("Screens_Desc"),
            item("screen-layout", "Screens_Layout", Text(|s| &mut s.screen_layout)),
            item("game-focus", "Settings_GameFocusMode", Text(|s| &mut s.game_focus_mode)),
            #[cfg(windows)]
            item("game-capture", "Settings_GameCapture", Switch(|s| &mut s.game_capture_enabled))
                .about("Settings_GameCapture_Desc"),
            item("fps", "Settings_FrameRate", Number(|s| &mut s.frame_rate)).range(1, 500),
            item("resolution", "Settings_OutputResolution", Number(|s| &mut s.output_resolution_height)),
        ],
    ),
    (
        "Settings_Group_Encoding",
        &[
            item("codec", "Settings_Codec", Text(|s| &mut s.codec_name)),
            #[cfg(windows)]
            item("hdr", "Settings_Hdr", Text(|s| &mut s.hdr_mode)).about("Settings_Hdr_Desc"),
            item("bitrate", "Settings_Bitrate", Number(|s| &mut s.bitrate_kbps)).range(3, 100),
            item("gpu", "Settings_Gpu", Number(|s| &mut s.gpu_index)),
            item("format", "Settings_Format", Text(|s| &mut s.file_format)),
        ],
    ),
    (
        "Settings_Group_SystemAudio",
        &[
            item("output", "Settings_OutputDevice", Text(|s| &mut s.system_audio_device_id)),
            item("system-sound", "Editor_TrackSystem", Switch(|s| &mut s.system_audio_enabled)),
            item("system-volume", "Settings_OutputLevel", Number(|s| &mut s.system_audio_volume)).range(0, 100),
            item("audio-source", "Settings_AudioMode", Text(|s| &mut s.audio_capture_mode)),
            item("audio-by-target", "Settings_AudioModeByTarget", Switch(|s| &mut s.audio_mode_by_target))
                .about("Settings_AudioModeByTarget_Desc"),
            item("audio-apps", "Cli_AudioApps", Apps).about("Cli_AudioApps_Desc"),
            item("game-sound", "Settings_GameSound", Switch(|s| &mut s.game_audio_enabled)),
            item("game-volume", "Cli_GameVolume", Number(|s| &mut s.game_audio_volume)).range(0, 100),
            item("separate-tracks", "Settings_SeparateTracks", Switch(|s| &mut s.separate_audio_tracks))
                .about("Settings_SeparateTracks_Desc"),
        ],
    ),
    (
        "Settings_Group_Mic",
        &[
            item("mic", "Cli_MicRecording", Switch(|s| &mut s.mic_enabled)),
            item("microphone", "Settings_Microphone", Text(|s| &mut s.microphone_id)),
            item("mic-volume", "Settings_MicVolume", Number(|s| &mut s.mic_volume)).range(0, 200),
            item("mic-mono", "Cli_MicMono", Switch(|s| &mut s.mic_mono)),
            item("noise-suppression", "Settings_NoiseSuppression", Switch(|s| &mut s.noise_suppression))
                .about("Settings_NoiseSuppressionHint"),
            item("sensitivity-auto", "Cli_SensitivityAuto", Switch(|s| &mut s.input_sensitivity_auto))
                .about("Settings_InputSensitivityHint"),
            item("sensitivity", "Settings_Threshold", Number(|s| &mut s.input_sensitivity_threshold)).range(0, 100),
            item("push-to-talk", "Settings_Ptt", Switch(|s| &mut s.ptt_enabled)).about("Settings_Ptt_Desc"),
            item("key-talk", "Settings_PttKey", Hotkey(|s| &mut s.ptt_key, None)),
        ],
    ),
    (
        "Settings_Group_Hotkey",
        &[
            item(
                "key-save",
                "Settings_Hotkey_SaveReplay",
                Hotkey(|s| &mut s.hotkey_key, Some(|s| &mut s.hotkey_modifiers)),
            ),
            item(
                "key-screenshot",
                "Settings_Hotkey_Screenshot",
                Hotkey(|s| &mut s.screenshot_key, Some(|s| &mut s.screenshot_modifiers)),
            ),
            item("key-pause", "Settings_Hotkey_Pause", Hotkey(|s| &mut s.pause_key, Some(|s| &mut s.pause_modifiers))),
            item(
                "key-record",
                "Settings_Hotkey_Record",
                Hotkey(|s| &mut s.record_key, Some(|s| &mut s.record_modifiers)),
            ),
        ],
    ),
    (
        "Settings_Group_LibraryDisk",
        &[
            item("library", "Settings_LibraryFolder", Text(|s| &mut s.library_path)),
            item("cleanup", "Settings_AutoCleanup", Switch(|s| &mut s.auto_cleanup_enabled))
                .about("Settings_AutoCleanup_Desc"),
            item("limit", "Settings_StorageLimit", Number(|s| &mut s.max_library_size_gb)),
        ],
    ),
    (
        "Settings_Title",
        &[
            item("theme", "Settings_Theme", Theme),
            item("language", "Settings_Language", Text(|s| &mut s.language)),
            item("autostart", "Settings_AutoStart", Switch(|s| &mut s.auto_start_recording))
                .about("Settings_AutoStart_Desc"),
            item("statistics", "Stats_Keep", Switch(|s| &mut s.usage_statistics)).about("Stats_Keep_Desc"),
            item("telemetry", "Telemetry_Enable", Switch(|s| &mut s.telemetry)).about("Telemetry_Desc"),
        ],
    ),
];
pub fn find(id: &str) -> Option<&'static Item> {
    GROUPS.iter().flat_map(|(_, items)| *items).find(|i| i.id == id)
}

/// What this PC has. Asking takes a moment: not for the main thread.
#[derive(Default)]
pub struct Hardware {
    pub monitors: Vec<MonitorInfo>,
    pub microphones: Vec<MicrophoneInfo>,
    pub outputs: Vec<MicrophoneInfo>,
    pub gpus: Vec<hardware::GpuInfo>,
    pub codecs: Vec<&'static str>,
    pub profile: hardware::MachineProfile,
}
impl Hardware {
    pub fn probe(s: &S) -> Self {
        use lag_capture::encoder::{available, CodecTier};
        let encoders = available();
        let capabilities: Vec<_> = encoders
            .iter()
            .map(|e| hardware::EncoderCapability {
                friendly_name: e.friendly_name.into(),
                is_hardware: e.is_hardware,
                tier: match e.tier {
                    CodecTier::H264 => hardware::CodecTier::H264,
                    CodecTier::Hevc => hardware::CodecTier::Hevc,
                    CodecTier::Av1 => hardware::CodecTier::Av1,
                },
            })
            .collect();
        let codecs = [(CodecTier::H264, "h264"), (CodecTier::Hevc, "hevc"), (CodecTier::Av1, "av1")];
        Self {
            monitors: hardware::get_available_monitors(),
            microphones: hardware::get_microphones().into_iter().filter(|m| m.id != "default").collect(),
            outputs: hardware::get_output_devices(),
            gpus: hardware::get_gpu_adapters(),
            codecs: codecs
                .into_iter()
                .filter(|(t, _)| encoders.iter().any(|e| e.tier == *t))
                .map(|(_, id)| id)
                .collect(),
            profile: hardware::MachineProfile::capture(
                s.library_path.as_deref().map(std::path::Path::new),
                &capabilities,
            ),
        }
    }
}

/// One value to choose.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// As settings.json has it.
    raw: String,
    /// As the command line takes it.
    pub word: String,
    pub shown: String,
}
fn choice(raw: impl ToString, word: impl ToString, shown: impl Into<String>) -> Choice {
    Choice { raw: raw.to_string(), word: word.to_string(), shown: shown.into() }
}
fn length(seconds: i32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
fn devices(of: &[MicrophoneInfo]) -> Vec<Choice> {
    let mut all = vec![choice("", "default", tr("Option_DefaultDevice"))];
    all.extend(of.iter().map(|d| choice(&d.id, &d.name, d.name.clone())));
    all
}
pub fn choices(item: &Item, h: &Hardware) -> Vec<Choice> {
    let auto = |raw: &str| choice(raw, "auto", tr("Option_Auto"));
    match item.id {
        _ if matches!(item.field, Switch(_)) => {
            vec![choice("false", "off", tr("Cli_Off")), choice("true", "on", tr("Cli_On"))]
        }
        "buffer" => presets::BUFFER_RUNGS.iter().map(|s| choice(s, s, length(*s))).collect(),
        "display" => h
            .monitors
            .iter()
            .map(|m| choice(&m.stable_id, m.device_name.trim_start_matches(r"\\.\"), m.label()))
            .collect(),
        "screen-layout" => lag_core::screens::Layout::ALL
            .iter()
            .map(|l| choice(l.key(), l.key(), tr(l.label())))
            .collect(),
        "game-focus" => vec![
            choice("game", "game", tr("GameFocus_KeepGame")),
            choice("desktop", "desktop", tr("GameFocus_Desktop")),
        ],
        "fps" => [24, 30, 60, 120, 144, 165, 240, 360].iter().map(|f| choice(f, f, f.to_string())).collect(),
        "resolution" => std::iter::once(choice(0, "native", tr("Option_Native")))
            .chain([2160, 1440, 1080, 720].iter().map(|h| choice(h, h, format!("{h}p"))))
            .collect(),
        "codec" => std::iter::once(auto(""))
            .chain(h.codecs.iter().map(|c| {
                choice(
                    c,
                    c,
                    match *c {
                        "hevc" => "H.265 (HEVC)",
                        "av1" => "AV1",
                        _ => "H.264",
                    },
                )
            }))
            .collect(),
        "hdr" => vec![auto("auto"), choice("off", "off", tr("Cli_Off"))],
        "bitrate" => std::iter::once(auto("-1"))
            .chain(
                presets::BITRATE_RUNGS
                    .iter()
                    .map(|b| choice(b, b / 1000, format!("{} {}", b / 1000, tr("Settings_Bitrate_CustomSuffix")))),
            )
            .collect(),
        "gpu" => {
            std::iter::once(auto("-1")).chain(h.gpus.iter().map(|g| choice(g.index, g.index, g.name.clone()))).collect()
        }
        "format" => ["mp4", "mov", "mkv"].iter().map(|f| choice(f, f, f.to_uppercase())).collect(),
        "output" => devices(&h.outputs),
        "microphone" => devices(&h.microphones),
        "audio-source" => vec![choice("all", "all", tr("AudioMode_All")), choice("apps", "apps", tr("AudioMode_Apps"))],
        "limit" => presets::STORAGE_RUNGS.iter().map(|g| choice(g, g, format!("{g} GB"))).collect(),
        "language" => i18n::LANGUAGES.iter().map(|l| choice(l.code, l.code, l.display)).collect(),
        "theme" => crate::theme::list().into_iter().map(|(id, name)| choice(&id, &id, name)).collect(),
        _ => Vec::new(),
    }
}
/// The value in settings.json's terms.
fn raw(item: &Item, s: &S) -> String {
    let mut s = s.clone();
    match item.field {
        Switch(f) => f(&mut s).to_string(),
        Number(f) => f(&mut s).to_string(),
        Text(f) => f(&mut s).clone().unwrap_or_default(),
        Hotkey(key, held) => hotkey(key(&mut s.clone()), &held.and_then(|h| h(&mut s).clone())),
        Monitor => s.monitor_stable_id.unwrap_or_default(),
        Apps => {
            let on = s.audio_apps.iter().flatten().filter(|a| a.enabled);
            on.filter_map(|a| a.exe.clone()).collect::<Vec<_>>().join(", ")
        }
        Theme => crate::theme::chosen(),
    }
}
fn current(item: &Item, s: &S, h: &Hardware) -> Option<usize> {
    let raw = raw(item, s);
    let all = choices(item, h);
    all.iter().position(|c| c.raw == raw).or_else(|| match item.id {
        // what the recorder takes when nothing (or a device that is gone) is saved
        "display" => h.monitors.iter().position(|m| m.is_primary).or((!h.monitors.is_empty()).then_some(0)),
        "microphone" | "output" => Some(0),
        _ => None,
    })
}
/// (for the command line, for people)
pub fn value(item: &Item, s: &S, h: &Hardware) -> (String, String) {
    if let Some(c) = current(item, s, h).and_then(|i| choices(item, h).into_iter().nth(i)) {
        return (c.word, c.shown);
    }
    let raw = raw(item, s);
    let (word, shown) = match item.id {
        "library" => {
            let dir = lag_service::recorder::library_path(s);
            (dir.clone(), dir)
        }
        "bitrate" => {
            let mbit = raw.parse().unwrap_or(0) / 1000;
            (mbit.to_string(), format!("{mbit} {}", tr("Settings_Bitrate_CustomSuffix")))
        }
        _ if item.range.1 >= 100 && item.id != "fps" => (raw.clone(), format!("{raw}%")),
        _ => (raw.clone(), raw),
    };
    let shown = if shown.is_empty() { "—".into() } else { shown };
    (word, shown)
}
/// The value before (-1) or after (1) this one; the ends stay. False: it has to be typed.
pub fn step(item: &Item, s: &mut S, h: &Hardware, by: i32) -> bool {
    let all = choices(item, h);
    if !all.is_empty() {
        let next = match current(item, s, h) {
            // two values: any key changes it
            Some(at) if all.len() == 2 => 1 - at,
            Some(at) => at.saturating_add_signed(by as isize).min(all.len() - 1),
            None => 0,
        };
        write(item, s, &all[next].raw, h);
        return true;
    }
    if let (Number(f), (min, max)) = (item.field, item.range) {
        let now = *f(s);
        *f(s) = (now + by * 5).clamp(min, max);
        return true;
    }
    false
}
/// What was typed. Err: the values that are allowed.
pub fn set(item: &Item, s: &mut S, text: &str, h: &Hardware) -> Result<(), String> {
    let text = text.trim();
    let all = choices(item, h);
    let same = |a: &str| a.to_lowercase() == text.to_lowercase();
    let part = |c: &&Choice| !text.is_empty() && c.shown.to_lowercase().contains(&text.to_lowercase());
    let found = all.iter().find(|c| same(&c.word) || same(&c.shown)).or_else(|| {
        // a part of a device's name, when only one has it
        let mut some = all.iter().filter(part);
        some.next().filter(|_| some.next().is_none() && matches!(item.id, "microphone" | "output" | "gpu" | "display"))
    });
    if let Some(c) = found {
        write(item, s, &c.raw, h);
        return Ok(());
    }
    let (min, max) = item.range;
    let allowed = || {
        let mut words: Vec<_> = all.iter().map(|c| c.word.clone()).collect();
        if max > 0 {
            words.push(format!("{min}-{max}"));
        }
        words.join(", ")
    };
    match item.field {
        Number(f) if max > 0 => match text.trim_end_matches('%').parse::<i32>() {
            Ok(n) if (min..=max).contains(&n) => *f(s) = if item.id == "bitrate" { n * 1000 } else { n },
            _ => return Err(allowed()),
        },
        Hotkey(key, held) => {
            let (k, h) = read_hotkey(text, held.is_some()).ok_or("Alt+F10, Ctrl+Shift+S, none")?;
            *key(s) = Some(k);
            if let Some(held) = held {
                *held(s) = Some(h);
            }
        }
        Text(f) if item.id == "library" => {
            let dir = std::path::Path::new(text);
            if !dir.is_absolute() || std::fs::create_dir_all(dir).is_err() {
                return Err(lag_service::system::default_library().display().to_string());
            }
            *f(s) = Some(text.into());
        }
        Apps => write(item, s, text, h),
        _ => return Err(allowed()),
    }
    Ok(())
}
fn write(item: &Item, s: &mut S, raw: &str, h: &Hardware) {
    match item.field {
        Switch(f) => *f(s) = raw == "true",
        Number(f) => *f(s) = raw.parse().unwrap_or_default(),
        Text(f) => *f(s) = Some(raw.into()),
        Monitor => {
            if let Some(m) = h.monitors.iter().find(|m| m.stable_id == raw) {
                s.monitor_stable_id = Some(m.stable_id.clone());
                s.monitor_device_name = Some(m.device_name.clone());
            }
        }
        Apps => {
            let old = s.audio_apps.take().unwrap_or_default();
            let volume = |exe: &str| old.iter().find(|a| a.exe.as_deref() == Some(exe)).map_or(100, |a| a.volume);
            let names = raw.split(',').map(str::trim).filter(|n| !n.is_empty());
            let apps = names.map(|n| AppAudioSetting { exe: Some(n.into()), enabled: true, volume: volume(n) });
            s.audio_apps = Some(apps.collect());
        }
        Theme => {
            if let Err(e) = crate::theme::choose(raw) {
                log::warn!("[Theme] not saved: {e}");
            }
        }
        Hotkey(..) => {}
    }
}

fn hotkey(key: &Option<String>, held: &Option<String>) -> String {
    let key = key.as_deref().unwrap_or_default();
    if hotkeys::virtual_key(key) == 0 {
        return String::new();
    }
    let held = held.as_deref().unwrap_or_default();
    let mut parts: Vec<_> = ["Ctrl", "Alt", "Shift", "Meta"].into_iter().filter(|m| held.contains(m)).collect();
    parts.push(key.trim_start_matches("Vc"));
    parts.join("+")
}
/// `Alt+F10` as settings.json has it; `none` takes the key away.
fn read_hotkey(text: &str, may_hold: bool) -> Option<(String, String)> {
    if text.eq_ignore_ascii_case("none") {
        return Some(("VcUndefined".into(), "None".into()));
    }
    let mut parts: Vec<_> = text.split('+').map(str::trim).collect();
    let last = parts.pop()?.to_lowercase();
    let mut letters = last.chars();
    // the names have capitals inside: PageUp, PrintScreen
    let named = ["PageUp", "PageDown", "PrintScreen"].into_iter().find(|n| n.to_lowercase() == last);
    let key = match named {
        Some(name) => name.to_owned(),
        None => letters.next()?.to_uppercase().chain(letters).collect(),
    };
    let held: Option<Vec<_>> = parts
        .iter()
        .map(|p| match p.to_lowercase().as_str() {
            "ctrl" | "control" => Some("LeftCtrl"),
            "alt" => Some("LeftAlt"),
            "shift" => Some("LeftShift"),
            "meta" | "win" | "super" => Some("LeftMeta"),
            _ => None,
        })
        .collect();
    let held = held.filter(|h| may_hold || h.is_empty())?;
    let held = if held.is_empty() { "None".into() } else { held.join(", ") };
    (hotkeys::virtual_key(&key) != 0).then(|| (format!("Vc{key}"), held))
}

pub fn load() -> S {
    let saved = lag_core::settings::default_path().and_then(|p| S::load(&p).ok().flatten());
    let new = saved.is_none();
    let mut s = saved.unwrap_or_default();
    s.introduce_system_theme(new);
    s.retire_themes();
    s.buffer_seconds = lag_service::recorder::buffer_seconds(&s);
    s
}
/// Writes the settings and tells the Lag that runs.
pub fn save(s: &S) -> std::io::Result<()> {
    s.save(&lag_core::settings::default_path().ok_or(std::io::ErrorKind::NotFound)?)
}
/// A preset's values, as in the window version.
pub fn apply_preset(s: &mut S, h: &Hardware, intent: presets::RecordingIntent) {
    let p = presets::resolve(intent, &h.profile);
    s.output_resolution_height = p.target_height;
    s.frame_rate = p.fps;
    s.codec_name = Some(p.codec_id);
    s.bitrate_kbps = p.bitrate_kbps;
    s.buffer_seconds = p.buffer_seconds;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hardware() -> Hardware {
        let mic = |id: &str, name: &str| MicrophoneInfo { id: id.into(), name: name.into() };
        Hardware {
            microphones: vec![mic("1", "Blue Yeti"), mic("2", "HyperX Cloud"), mic("3", "HyperX SoloCast")],
            codecs: vec!["h264", "hevc"],
            ..Default::default()
        }
    }
    fn after(id: &str, text: &str) -> Result<(String, String), String> {
        let (mut s, h, item) = (S::default(), hardware(), find(id).unwrap());
        set(item, &mut s, text, &h).map(|()| value(item, &s, &h))
    }
    #[test]
    fn values_from_the_command_line() {
        i18n::set_language("en");
        let word = |id, text| after(id, text).unwrap().0;
        assert_eq!(word("telemetry", "off"), "off");
        assert_eq!(word("buffer", "120"), "120");
        assert_eq!(after("buffer", "2:00").unwrap().1, "2:00");
        assert_eq!(word("fps", "90"), "90");
        assert_eq!(after("bitrate", "22").unwrap().0, "22");
        assert_eq!(word("bitrate", "AUTO"), "auto");
        assert_eq!(word("microphone", "yeti"), "Blue Yeti");
        assert_eq!(after("mic-volume", "150%").unwrap().1, "150%");
        assert_eq!(word("audio-apps", "discord.exe,  spotify.exe"), "discord.exe, spotify.exe");
        assert_eq!(after("microphone", "hyperx").unwrap_err(), "default, Blue Yeti, HyperX Cloud, HyperX SoloCast");
        assert_eq!(after("telemetry", "maybe").unwrap_err(), "off, on");
        assert!(after("mic-volume", "900").unwrap_err().contains("0-200"));
        assert!(after("library", "relative/folder").is_err());
    }
    #[test]
    fn hotkeys_from_text() {
        assert_eq!(after("key-save", "ctrl + shift+s").unwrap().0, "Ctrl+Shift+S");
        assert_eq!(after("key-save", "pageup").unwrap().0, "PageUp");
        assert_eq!(after("key-save", "none").unwrap(), (String::new(), "—".into()));
        assert_eq!(after("key-talk", "v").unwrap().0, "V");
        assert!(after("key-talk", "alt+v").is_err() && after("key-save", "alt+nothing").is_err());
        assert_eq!(value(find("key-save").unwrap(), &S::default(), &hardware()).0, "Alt+F10");
    }
    #[test]
    fn arrows_go_through_the_values() {
        let (mut s, h) = (S::default(), hardware());
        let mut go = |id: &str, by| {
            let item = find(id).unwrap();
            step(item, &mut s, &h, by).then(|| value(item, &s, &h).0)
        };
        assert_eq!(go("codec", 1).unwrap(), "h264");
        assert_eq!(go("codec", 1).unwrap(), "hevc");
        assert_eq!(go("codec", 1).unwrap(), "hevc");
        assert_eq!(go("telemetry", 1).unwrap(), "off");
        assert_eq!(go("telemetry", 1).unwrap(), "on");
        assert_eq!(go("mic-volume", -1).unwrap(), "95");
        assert_eq!(go("library", 1), None);
        assert_eq!(go("key-save", 1), None);
    }
    #[test]
    fn every_setting_has_a_name() {
        i18n::set_language("en");
        let mut ids = std::collections::HashSet::new();
        for item in GROUPS.iter().flat_map(|(group, items)| {
            assert_ne!(tr(group), *group);
            *items
        }) {
            assert!(ids.insert(item.id), "{} twice", item.id);
            assert_ne!(tr(item.label), item.label);
            assert!(item.about.is_empty() || tr(item.about) != item.about, "{}", item.about);
        }
    }
}
