//! Statistics, two separate things with a switch each:
//! * the user's own numbers (`UsageStatistics`): `stats.json` next to the settings, never sent anywhere;
//! * the anonymous telemetry (`Telemetry`): how many people use Lag, and how many of them saved 10, 100, 1000 or
//!   10 000 replays. Nothing about the person or the PC is sent: Lag downloads an empty file from Lag's page on
//!   GitHub, once for each step, and GitHub adds one to the number of its downloads. `SIGNALS` is all there is.
//!
//! It waits until the user has been told of it (`told`) and Lag has run for ten minutes, so there is time to
//! switch it off before anything is sent. Off: no request is made.
use lag_core::settings::SettingsData;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

/// Which Lag this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Window,
    Terminal,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Stats {
    /// The first day with a number, `2026-12-23`.
    pub since: String,
    pub replays: u64,
    pub replay_seconds: f64,
    pub replay_bytes: u64,
    pub longest_replay: f64,
    pub screenshots: u64,
    pub recordings: u64,
    pub recorded_seconds: f64,
    /// Replays by game. Desktop replays have no game and are not here.
    pub games: BTreeMap<String, u64>,
    /// The last day with a replay and how many it had; the best day so far.
    pub day: (String, u64),
    pub best_day: (String, u64),
    /// The user has seen that there is an anonymous telemetry, and where its switch is.
    pub told: bool,
    /// The signals that went out. Each goes out once.
    pub counted: Vec<String>,
}
impl Stats {
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }
    /// Write-then-rename, so a crash never leaves half a file.
    fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }
    fn begin(&mut self, today: &str) {
        if self.since.is_empty() {
            self.since = today.into();
        }
    }
    fn replay(&mut self, today: &str, game: Option<&str>, seconds: f64, bytes: u64) {
        self.begin(today);
        self.replays += 1;
        self.replay_seconds += seconds;
        self.replay_bytes += bytes;
        self.longest_replay = self.longest_replay.max(seconds);
        if let Some(game) = game.map(str::trim).filter(|g| !g.is_empty()) {
            *self.games.entry(game.to_owned()).or_default() += 1;
        }
        if self.day.0 != today {
            self.day = (today.into(), 0);
        }
        self.day.1 += 1;
        if self.day.1 > self.best_day.1 {
            self.best_day = self.day.clone();
        }
    }
    /// The game with the most replays.
    pub fn favourite(&self) -> Option<(&str, u64)> {
        // the first of equals, by name
        self.games.iter().rev().max_by_key(|(_, n)| **n).map(|(game, n)| (game.as_str(), *n))
    }
    /// The numbers go. What was counted stays counted: the same person is not a second one.
    fn erase(&mut self) {
        *self = Self { told: self.told, counted: std::mem::take(&mut self.counted), ..Default::default() };
    }
    /// The signals whose time has come and that have not gone out.
    fn due(&self, face: Face) -> Vec<&'static str> {
        let mut due = vec![SIGNALS[usize::from(cfg!(target_os = "linux"))].0];
        if face == Face::Terminal {
            due.push(TERMINAL);
        }
        due.extend(SIGNALS.iter().filter(|(_, replays)| *replays > 0 && self.replays >= *replays).map(|(name, _)| *name));
        due.retain(|name| !self.counted.iter().any(|c| c == name));
        due
    }
}

const TERMINAL: &str = "terminal";
/// All that can ever be sent: the name of the empty file, and after how many replays (0: one more person uses Lag).
pub const SIGNALS: [(&str, u64); 7] = [
    ("windows", 0),
    ("linux", 0),
    (TERMINAL, 0),
    ("replays-10", 10),
    ("replays-100", 100),
    ("replays-1000", 1000),
    ("replays-10000", 10_000),
];
/// A release of its own: its numbers are not spread over the versions, and it is never "the latest Lag".
fn address(signal: &str) -> String {
    format!("https://github.com/shkbb/Lag/releases/download/telemetry/{signal}.txt")
}

struct Keeper {
    path: PathBuf,
    stats: Stats,
    face: Face,
    personal: bool,
    /// Since when the running recording records; None: none, or paused.
    recording: Option<Instant>,
}
impl Keeper {
    fn change(&mut self, change: impl FnOnce(&mut Stats, &str)) {
        change(&mut self.stats, &chrono::Local::now().format("%Y-%m-%d").to_string());
        if let Err(e) = self.stats.save(&self.path) {
            log::warn!("[Stats] not written: {e}");
        }
    }
    fn pause_clock(&mut self) {
        if let Some(since) = self.recording.take() {
            if self.personal {
                self.change(|s, _| s.recorded_seconds += since.elapsed().as_secs_f64());
            }
        }
    }
}
static KEEPER: Mutex<Option<Keeper>> = Mutex::new(None);
/// The anonymous telemetry is switched on.
static TELEMETRY: AtomicBool = AtomicBool::new(false);

fn with(f: impl FnOnce(&mut Keeper)) {
    if let Some(keeper) = KEEPER.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f(keeper);
    }
}

/// `1:05:09`, `0:42`
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
/// The numbers for people: the i18n key of each and its text. What is still nothing is left out.
pub fn lines(s: &Stats) -> Vec<(&'static str, String)> {
    let day = |d: &str| {
        chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map_or_else(|_| d.to_owned(), |d| d.format("%d.%m.%Y").to_string())
    };
    let size = lag_core::clip::ReplayClip::<()> { file_size: s.replay_bytes as i64, ..Default::default() };
    [
        (s.replays > 0, "Stats_Replays", format!("{} · {}", s.replays, size.file_size_display())),
        (s.replay_seconds >= 1., "Stats_ReplayTime", clock(s.replay_seconds)),
        (s.longest_replay >= 1., "Stats_Longest", clock(s.longest_replay)),
        (s.screenshots > 0, "Stats_Screenshots", s.screenshots.to_string()),
        (s.recorded_seconds >= 1., "Stats_Recorded", clock(s.recorded_seconds)),
        (!s.games.is_empty(), "Stats_Game", s.favourite().map_or(String::new(), |(g, n)| format!("{g} · {n}"))),
        (s.best_day.1 > 0, "Stats_BestDay", format!("{} · {}", day(&s.best_day.0), s.best_day.1)),
    ]
    .into_iter()
    .filter(|(there, ..)| *there)
    .map(|(_, label, text)| (label, text))
    .collect()
}

/// `stats.json` next to the settings.
pub fn file() -> Option<PathBuf> {
    lag_core::hardware::config_dir().map(|d| d.join("Lag").join("stats.json"))
}
/// From here on this Lag keeps statistics. Before (tests, `--snapshot`, UI checks) every call here does nothing.
pub fn start(settings: &SettingsData, face: Face) {
    let Some(path) = file() else { return };
    let stats = Stats::load(&path);
    let keeper = Keeper { path, stats, face, personal: settings.usage_statistics, recording: None };
    *KEEPER.lock().unwrap_or_else(|e| e.into_inner()) = Some(keeper);
    TELEMETRY.store(settings.telemetry, Ordering::Release);
    if a_real_lag() {
        std::thread::spawn(telemetry);
    }
}
/// The settings changed: both switches work at once.
pub fn settings_changed(settings: &SettingsData) {
    // who switches it on has read what it is
    if settings.telemetry && !TELEMETRY.swap(settings.telemetry, Ordering::AcqRel) {
        told();
    }
    TELEMETRY.store(settings.telemetry, Ordering::Release);
    with(|k| {
        if k.personal && !settings.usage_statistics {
            k.pause_clock();
        }
        k.personal = settings.usage_statistics;
    });
}
/// The numbers of now. The time of the running recording is in them.
pub fn current() -> Stats {
    let mut stats = None;
    with(|k| {
        let mut now = k.stats.clone();
        if let Some(since) = k.recording.filter(|_| k.personal) {
            now.recorded_seconds += since.elapsed().as_secs_f64();
        }
        stats = Some(now);
    });
    stats.unwrap_or_else(|| file().map(|f| Stats::load(&f)).unwrap_or_default())
}
pub fn erase() {
    with(|k| k.change(|s, _| s.erase()));
}
/// The user has not heard of the anonymous telemetry yet.
pub fn news() -> bool {
    let mut news = false;
    with(|k| news = !k.stats.told);
    news && TELEMETRY.load(Ordering::Acquire)
}
/// They have now.
pub fn told() {
    with(|k| k.change(|s, _| s.told = true));
}

pub(crate) fn replay_saved(file: &str, game: Option<&str>, seconds: f64) {
    let bytes = std::fs::metadata(file).map_or(0, |m| m.len());
    with(|k| {
        if k.personal {
            k.change(|s, today| s.replay(today, game, seconds, bytes));
        }
    });
}
pub(crate) fn screenshot_saved() {
    with(|k| {
        if k.personal {
            k.change(|s, today| {
                s.begin(today);
                s.screenshots += 1;
            });
        }
    });
}
pub(crate) fn recording_started() {
    with(|k| {
        k.pause_clock();
        k.recording = Some(Instant::now());
        if k.personal {
            k.change(|s, today| {
                s.begin(today);
                s.recordings += 1;
            });
        }
    });
}
pub(crate) fn recording_paused(paused: bool) {
    with(|k| {
        if paused {
            k.pause_clock();
        } else if k.recording.is_none() {
            k.recording = Some(Instant::now());
        }
    });
}
pub(crate) fn recording_stopped() {
    with(Keeper::pause_clock);
}

/// Not one that a developer has just built: those are not users.
fn a_real_lag() -> bool {
    let built = |p: PathBuf| p.components().any(|c| c.as_os_str() == "target");
    !cfg!(debug_assertions) && std::env::current_exe().is_ok_and(|p| !built(p))
}
/// The thread of the anonymous telemetry.
fn telemetry() {
    const FIRST: Duration = Duration::from_secs(10 * 60);
    const LATER: Duration = Duration::from_secs(60 * 60);
    std::thread::sleep(FIRST);
    loop {
        send_due(|url| {
            use lag_cloud_drive::http::{send_collect, HttpClient, Method, Request};
            let http = lag_cloud_drive::NativeHttp::new().map_err(|e| e.to_string())?;
            let http: &dyn HttpClient = &http;
            let request = Request::new(Method::Get, url).header("User-Agent", "Lag");
            match send_collect(http, request) {
                Ok((answer, _)) if answer.ok() => Ok(()),
                Ok((answer, _)) => Err(format!("HTTP {}", answer.status)),
                Err(e) => Err(e.to_string()),
            }
        });
        std::thread::sleep(LATER);
    }
}
fn send_due(send: impl Fn(&str) -> Result<(), String>) {
    let mut due = Vec::new();
    with(|k| {
        if k.stats.told {
            due = k.stats.due(k.face);
        }
    });
    for signal in due {
        // looked at before every request: switched off means none
        if !TELEMETRY.load(Ordering::Acquire) {
            return;
        }
        match send(&address(signal)) {
            Ok(()) => with(|k| k.change(|s, _| s.counted.push(signal.into()))),
            // no network: the next time
            Err(e) => {
                log::info!("[Telemetry] not sent yet: {e}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn numbers_add_up() {
        let mut s = Stats::default();
        s.replay("2026-12-23", Some("Doom"), 30., 100);
        s.replay("2026-12-23", Some("Quake"), 60., 100);
        s.replay("2026-12-24", Some("Quake"), 15., 50);
        s.replay("2026-12-24", None, 15., 50);
        assert_eq!((s.since.as_str(), s.replays, s.replay_seconds, s.replay_bytes), ("2026-12-23", 4, 120., 300));
        assert_eq!(s.longest_replay, 60.);
        assert_eq!(s.favourite(), Some(("Quake", 2)));
        // the first of two equal days
        assert_eq!(s.best_day, ("2026-12-23".into(), 2));
        s.replay("2026-12-24", None, 1., 1);
        assert_eq!(s.best_day, ("2026-12-24".into(), 3));
    }
    #[test]
    fn a_file_comes_back_as_it_was_and_a_broken_one_is_a_new_beginning() {
        let path = std::env::temp_dir().join(format!("lag-stats-{}", std::process::id())).join("stats.json");
        let mut s = Stats::default();
        s.replay("2026-12-23", Some("Відьмак 3"), 30., 100);
        s.save(&path).unwrap();
        assert_eq!(Stats::load(&path), s);
        std::fs::write(&path, "{ half").unwrap();
        assert_eq!(Stats::load(&path), Stats::default());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    #[test]
    fn a_step_is_due_once() {
        let person = if cfg!(target_os = "linux") { "linux" } else { "windows" };
        let mut s = Stats::default();
        assert_eq!(s.due(Face::Window), [person]);
        assert_eq!(s.due(Face::Terminal), [person, "terminal"]);
        s.replays = 100;
        s.counted = vec![person.into(), "replays-10".into()];
        assert_eq!(s.due(Face::Window), ["replays-100"]);
        s.erase();
        assert_eq!(s.replays, 0);
        assert!(s.due(Face::Window).is_empty(), "erased numbers do not make a new person");
    }
    /// The one test with the shared keeper: what is sent, and when nothing is.
    #[test]
    fn only_told_and_switched_on_is_counted() {
        let path = std::env::temp_dir().join(format!("lag-count-{}", std::process::id())).join("stats.json");
        let keeper =
            Keeper { path: path.clone(), stats: Stats::default(), face: Face::Window, personal: true, recording: None };
        *KEEPER.lock().unwrap() = Some(keeper);
        let sent = RefCell::new(Vec::new());
        let send = |url: &str| {
            sent.borrow_mut().push(url.to_owned());
            Ok(())
        };
        TELEMETRY.store(true, Ordering::Release);
        assert!(news());
        send_due(send);
        assert!(sent.borrow().is_empty(), "not told yet");
        told();
        assert!(!news());
        settings_changed(&SettingsData { telemetry: false, ..Default::default() });
        send_due(send);
        assert!(sent.borrow().is_empty(), "switched off");
        settings_changed(&SettingsData::default());
        send_due(|_| Err("no network".into()));
        assert!(current().counted.is_empty(), "tried again later");
        send_due(send);
        send_due(send);
        let person = if cfg!(target_os = "linux") { "linux" } else { "windows" };
        // the address is all that leaves: no name, no number, nothing about the PC
        assert_eq!(*sent.borrow(), [format!("https://github.com/shkbb/Lag/releases/download/telemetry/{person}.txt")]);
        // the personal switch: off keeps what is there and adds nothing
        screenshot_saved();
        settings_changed(&SettingsData { usage_statistics: false, ..Default::default() });
        screenshot_saved();
        assert_eq!(current().screenshots, 1);
        *KEEPER.lock().unwrap() = None;
        TELEMETRY.store(false, Ordering::Release);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
