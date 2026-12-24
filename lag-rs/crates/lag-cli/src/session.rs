//! Recording: what the recorder, the hotkeys and the commands from outside do, the same with an interface and without.
//! It says what happened; the interface or `lag-cli daemon` shows it.
use crate::config;
use lag_capture::engine::{Access, EngineStatus, SaveError};
use lag_core::{
    i18n::{self, tr},
    settings::SettingsData,
};
use lag_service::{
    cloud::{self, CloudService},
    hotkeys::{self, Hotkeys, Press},
    library, recorder,
    recorder::{Event, RecorderService},
    remote, screenshot, sound, stats, system,
};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Bad,
}
/// Something to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub text: String,
    pub tone: Tone,
    /// The library changed: this file is new.
    pub clip: Option<PathBuf>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Recording,
    Paused,
    Stopping,
}

pub fn filled(key: &str, args: &[&str]) -> String {
    i18n::format(key, args).unwrap_or_else(|_| tr(key).to_owned())
}
pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub struct Session {
    pub settings: SettingsData,
    pub phase: Phase,
    pub saving: Option<Instant>,
    pub mic_off: bool,
    /// The game or the desktop that is recorded now.
    pub target: Option<String>,
    /// The screen is not there, or the desktop has not allowed it yet: the i18n key of why.
    pub waiting: Option<&'static str>,
    /// Seconds in the replay buffer, and how many it holds.
    pub buffered: f64,
    pub length: i32,
    pub cloud: Rc<CloudService>,
    recorder: RecorderService,
    keys: Hotkeys,
    events: Receiver<Event>,
    presses: Receiver<Press>,
    commands: Receiver<&'static str>,
    shots: (Sender<Option<PathBuf>>, Receiver<Option<PathBuf>>),
    notices: Vec<Notice>,
    toggled: Option<Instant>,
    polled: Instant,
}
impl Session {
    pub fn new(settings: SettingsData) -> Self {
        let (event, events) = channel();
        let (press, presses) = channel();
        let (command, commands) = channel();
        remote::listen(move |c| {
            // through the main thread: it wakes up for it
            let command = command.clone();
            lag_service::on_main(move || _ = command.send(c));
        });
        // no strip over the game here: its hotkey stays free
        let sink: hotkeys::Sink = std::sync::Arc::new(move |p| _ = press.send(p));
        let keys = Hotkeys::new(&for_hotkeys(&settings), sink);
        let cloud = CloudService::load();
        cloud.go_online();
        stats::start(&settings, stats::Face::Terminal);
        let length = recorder::buffer_seconds(&settings);
        let me = Self {
            settings,
            phase: Phase::Idle,
            saving: None,
            mic_off: false,
            target: None,
            waiting: None,
            buffered: 0.,
            length,
            cloud,
            recorder: RecorderService::new(move |e| drop(event.send(e))),
            keys,
            events,
            presses,
            commands,
            shots: channel(),
            notices: Vec::new(),
            toggled: None,
            polled: Instant::now(),
        };
        me.keep_the_limit();
        me
    }
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Recording | Phase::Paused)
    }
    /// The state in words.
    pub fn status(&self) -> String {
        match (self.phase, self.saving, self.waiting) {
            (Phase::Recording | Phase::Paused, Some(_), _) => tr("Status_Saving").into(),
            (Phase::Recording, _, Some(why)) => tr(why).into(),
            (Phase::Idle, ..) => tr("Status_Ready").into(),
            (Phase::Starting, ..) => tr("Status_Starting").into(),
            (Phase::Recording, ..) => tr("Status_Recording").into(),
            (Phase::Paused, ..) => tr("Status_Paused").into(),
            (Phase::Stopping, ..) => tr("Status_Stopping").into(),
        }
    }
    fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.notices.push(Notice { text: text.into(), tone, clip: None });
    }
    /// What happened since the last call. To be called after every piece of the main thread's work.
    pub fn turn(&mut self) -> Vec<Notice> {
        while let Ok(event) = self.events.try_recv() {
            self.event(event);
        }
        while let Ok(press) = self.presses.try_recv() {
            match press {
                Press::Action(i) => self.command(hotkeys::ACTIONS.get(i).copied().unwrap_or("")),
                Press::Talk(held) if self.active() && self.settings.ptt_enabled => {
                    self.recorder.mute_mic(!held || self.mic_off);
                }
                Press::Talk(_) => {}
            }
        }
        while let Ok(command) = self.commands.try_recv() {
            self.command(command);
        }
        while let Ok(shot) = self.shots.1.try_recv() {
            match shot {
                Some(path) => {
                    self.cloud.clip_saved(&path.to_string_lossy());
                    let text = format!("{}: {}", tr("Toast_ScreenshotSaved"), file_name(&path));
                    self.notices.push(Notice { text, tone: Tone::Good, clip: Some(path) });
                }
                None => self.say(tr("Cli_NoScreenshot"), Tone::Bad),
            }
        }
        if self.saving.is_some_and(|since| since.elapsed() > Duration::from_secs(120)) {
            self.saving = None;
            self.say(filled("Status_SaveError", &["timeout"]), Tone::Bad);
        }
        if self.active() && self.polled.elapsed() >= Duration::from_millis(900) {
            self.polled = Instant::now();
            self.recorder.poll();
        }
        std::mem::take(&mut self.notices)
    }
    /// A hotkey's or an outside command's own name (`hotkeys::ACTIONS`, `remote`).
    pub fn command(&mut self, command: &str) {
        match command {
            "save" => self.save(),
            "screenshot" => self.screenshot(),
            "pause" => self.pause(),
            "record" => self.toggle(),
            remote::SETTINGS => drop(self.change(config::load())),
            _ => {}
        }
    }
    pub fn toggle(&mut self) {
        // twice the same press is one
        let soon = self.toggled.is_some_and(|at| at.elapsed() < Duration::from_millis(1200));
        if soon || matches!(self.phase, Phase::Starting | Phase::Stopping) {
            return;
        }
        self.toggled = Some(Instant::now());
        if self.active() {
            self.stop();
            self.say(tr("Toast_RecordingStopped"), Tone::Plain);
        } else {
            self.phase = Phase::Starting;
            self.recorder.start(for_recorder(&self.settings), self.mic_off);
        }
    }
    fn stop(&mut self) {
        self.phase = Phase::Stopping;
        self.saving = None;
        self.target = None;
        self.waiting = None;
        self.buffered = 0.;
        self.recorder.stop();
    }
    pub fn pause(&mut self) {
        let paused = match self.phase {
            Phase::Recording => true,
            Phase::Paused => false,
            _ => return,
        };
        self.phase = if paused { Phase::Paused } else { Phase::Recording };
        self.recorder.pause(paused);
    }
    pub fn save(&mut self) {
        if !self.active() {
            self.say(tr("Cli_NotRecording"), Tone::Bad);
        } else if self.saving.is_none() {
            self.saving = Some(Instant::now());
            sound::play("save.wav");
            self.recorder.save();
        }
    }
    pub fn screenshot(&self) {
        let (settings, done) = (self.settings.clone(), self.shots.0.clone());
        std::thread::spawn(move || {
            let monitors = lag_core::hardware::get_available_monitors();
            let devices = recorder::Devices { monitors, ..Default::default() };
            let device = recorder::selected_monitor(&settings, &devices).map(|m| m.device_name.clone());
            let shot = screenshot::capture(device, recorder::library_path(&settings));
            if shot.is_some() {
                sound::play("screenshot.wav");
            }
            lag_service::on_main(move || drop(done.send(shot)));
        });
    }
    pub fn toggle_mic(&mut self) {
        self.mic_off = !self.mic_off;
        self.recorder.mute_mic(self.mic_off || self.settings.ptt_enabled);
    }
    /// Other settings. True: a part of them waits for the next start of the recording.
    pub fn change(&mut self, new: SettingsData) -> bool {
        let old = std::mem::replace(&mut self.settings, new);
        let s = &self.settings;
        if old == *s {
            return false;
        }
        i18n::set_language(s.language.as_deref().unwrap_or("en"));
        self.keys.update(&for_hotkeys(s));
        stats::settings_changed(s);
        if !self.active() {
            self.length = recorder::buffer_seconds(s);
            return false;
        }
        let devices = |s: &SettingsData| (s.mic_enabled, s.microphone_id.clone(), s.system_audio_device_id.clone());
        if devices(&old) != devices(s) {
            self.recorder.set_devices(s.clone());
        }
        if old.ptt_enabled != s.ptt_enabled {
            self.recorder.mute_mic(s.ptt_enabled || self.mic_off);
        }
        // these work at once; the rest is read when a recording starts
        let mut same = s.clone();
        same.language.clone_from(&old.language);
        same.mic_enabled = old.mic_enabled;
        same.microphone_id.clone_from(&old.microphone_id);
        same.system_audio_device_id.clone_from(&old.system_audio_device_id);
        same.ptt_enabled = old.ptt_enabled;
        same.usage_statistics = old.usage_statistics;
        same.telemetry = old.telemetry;
        same.auto_start_recording = old.auto_start_recording;
        same.auto_cleanup_enabled = old.auto_cleanup_enabled;
        same.max_library_size_gb = old.max_library_size_gb;
        for (new, old) in [
            (&mut same.hotkey_key, &old.hotkey_key),
            (&mut same.hotkey_modifiers, &old.hotkey_modifiers),
            (&mut same.screenshot_key, &old.screenshot_key),
            (&mut same.screenshot_modifiers, &old.screenshot_modifiers),
            (&mut same.pause_key, &old.pause_key),
            (&mut same.pause_modifiers, &old.pause_modifiers),
            (&mut same.record_key, &old.record_key),
            (&mut same.record_modifiers, &old.record_modifiers),
            (&mut same.ptt_key, &old.ptt_key),
        ] {
            new.clone_from(old);
        }
        same != old
    }
    /// The library's size limit, when it is switched on.
    fn keep_the_limit(&self) {
        let s = self.settings.clone();
        if !s.auto_cleanup_enabled {
            return;
        }
        std::thread::spawn(move || {
            let dir = library::resolve_library_dir(&s);
            let store = lag_core::metadata::ClipMetadataStore::for_user();
            let thumbnails = library::default_thumbnail_cache_dir().unwrap_or_default();
            library::storage::enforce_storage_quota(&dir, true, s.max_library_size_gb, store.as_ref(), &thumbnails);
        });
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Started(Ok(length)) => {
                self.phase = Phase::Recording;
                self.length = length;
                self.buffered = 0.;
                self.recorder.poll();
                self.say(tr("Toast_RecordingStarted"), Tone::Good);
            }
            Event::Started(Err(why)) => {
                self.phase = Phase::Idle;
                self.say(filled("Status_RecordError", &[&why]), Tone::Bad);
            }
            Event::Stopped => {
                if self.phase == Phase::Stopping {
                    self.phase = Phase::Idle;
                }
            }
            Event::Status(status) => self.engine(status, false),
            Event::Target(status) => self.engine(status, true),
            Event::ReplaySaved(path) => {
                self.saving = None;
                self.cloud.clip_saved(&path);
                self.keep_the_limit();
                let path = PathBuf::from(path);
                let text = filled("Status_ReplaySaved", &[&file_name(&path)]);
                self.notices.push(Notice { text, tone: Tone::Good, clip: Some(path) });
            }
            Event::ReplayFailed(why) => {
                // not saving: a part was written after all, and ReplaySaved has said so
                if self.saving.take().is_some() {
                    let why = tr(match why {
                        SaveError::Nothing => "Save_Nothing",
                        SaveError::Write => "Save_NotWritten",
                    });
                    self.say(filled("Status_SaveError", &[why]), Tone::Bad);
                }
            }
        }
    }
    fn engine(&mut self, status: EngineStatus, reconcile_pause: bool) {
        if !self.active() {
            return;
        }
        self.buffered = status.buffered_seconds;
        match status.access {
            Access::Asking => self.waiting = Some("Status_AskingScreen"),
            Access::Unavailable => self.waiting = Some("Status_NoScreen"),
            Access::Given => self.waiting = None,
            Access::Refused => {
                self.stop();
                return self.say(tr("Toast_ScreenRefused"), Tone::Bad);
            }
        }
        // the engine goes on by itself when another game comes
        if reconcile_pause {
            self.phase = if status.paused { Phase::Paused } else { Phase::Recording };
        }
        if !status.target_active {
            return;
        }
        let name = match status.target_name.trim() {
            name if status.target_is_game && !name.is_empty() => lag_core::metadata::normalize_game_name(name),
            _ => tr("Library_Desktop").to_owned(),
        };
        if lag_audio::take_game_audio_warning() && status.target_is_game && !status.paused {
            self.say(format!("{}: {name}", tr("Toast_GameAudioLost")), Tone::Bad);
        }
        self.target = Some(name);
    }
    /// Stops the recording and waits for it.
    pub fn end(self) {
        if !self.recorder.shutdown_blocking(Duration::from_secs(3)) {
            system::end_process();
        }
        cloud::set_local_guard(Default::default());
    }
}
fn for_hotkeys(s: &SettingsData) -> SettingsData {
    SettingsData { strip_enabled: false, ..s.clone() }
}
/// What the window version draws into the video is not a part of this one.
fn for_recorder(s: &SettingsData) -> SettingsData {
    SettingsData { overlay_enabled: false, ..s.clone() }
}
