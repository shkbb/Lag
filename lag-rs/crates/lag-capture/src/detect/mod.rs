//! Game detection (port of `Services/VfrCapture/GameDetector.cs`, reworked 2026-11-20 after the owner's CS2
//! replay came out as the ChatGPT window). Which window is "the game" to record:
//! * `windows`     reads the facts of every top-level window (process, class, title, true fullscreen, focus);
//! * `linux`       reads them from the processes: a program may not see the windows of others there;
//! * `library`     knows the games without a list of our own: the Windows games list + launcher folders;
//! * `gpu_history` tells a sustained 3D load (a game) from a spike (an app animating);
//! * `catalog`     names known games and engine windows, and excludes the shell, browsers, chat apps;
//! * `verdict`     turns those facts into "game or not, how sure, how strong" (pure);
//! * `lock_policy` decides when a running lock gives way to a better game or back to the desktop (pure).
mod catalog;
mod gpu_history;
mod library;
mod lock_policy;
mod verdict;

/// What runs on this PC: windows (Windows) or processes (Linux).
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

pub use lock_policy::{LockChange, LockReview};

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameCandidate {
    /// The window (Linux: the process).
    pub hwnd: isize,
    pub pid: u32,
    pub exe: String,
    pub game_name: String,
    pub score: i32,
    pub fullscreen: bool,
    /// From a certain source (known list, Windows games list, launcher install in use) vs. a guess.
    pub certain: bool,
}

/// A window that could be a game (Linux: a process).
struct Facts {
    hwnd: isize,
    pid: u32,
    /// Full path of the program.
    path: String,
    exe: String,
    title: String,
    /// Started by a game launcher (Linux: the launchers leave their mark in the process).
    launched: bool,
    engine_window: bool,
    /// Fills the recorded monitor with no title bar (borderless or exclusive fullscreen).
    fullscreen: bool,
    focused: bool,
    sustained_gpu: bool,
}

#[derive(Default)]
pub struct GameDetector {
    scanner: os::Scanner,
    library: library::GameLibrary,
}

impl GameDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every window that qualifies as a game right now (windows other than the recorded monitor's need a
    /// certain source: weak signals are measured against the recorded monitor).
    pub fn candidates(&mut self, monitor_device_id: Option<&str>) -> Vec<GameCandidate> {
        if self.library.refresh_if_stale() {
            self.scanner.forget();
        }
        let running = self.scanner.scan(monitor_device_id, &self.library);
        running.into_iter().filter_map(|w| self.judge(w)).collect()
    }

    /// The window to record: certain games first, then the highest score.
    pub fn find_best_game(&mut self, monitor_device_id: Option<&str>) -> Option<GameCandidate> {
        self.candidates(monitor_device_id).into_iter().max_by_key(|c| (c.certain, c.score))
    }

    /// Names normalized for case-insensitive audio-picker membership.
    pub fn running_game_exes(&mut self, monitor_device_id: Option<&str>) -> HashSet<String> {
        self.candidates(monitor_device_id).into_iter().map(|c| c.exe.to_lowercase()).collect()
    }

    /// Whether a running process is a game from a certain source (for a lock whose window does not qualify
    /// right now, e.g. minimized).
    pub fn is_certain_process(&mut self, pid: u32) -> bool {
        self.library.refresh_if_stale();
        os::program(pid).is_some_and(|p| {
            catalog::known_name(&p.exe).is_some() || p.launched || self.library.is_windows_game(&p.path)
        })
    }

    fn judge(&self, w: Facts) -> Option<GameCandidate> {
        let verdict = verdict::judge(&verdict::Evidence {
            exe: &w.exe,
            title: &w.title,
            windows_game: self.library.is_windows_game(&w.path),
            launcher_install: w.launched || self.library.is_launcher_install(&w.path),
            engine_window: w.engine_window,
            fullscreen: w.fullscreen,
            focused: w.focused,
            sustained_gpu: w.sustained_gpu,
        })?;
        Some(GameCandidate {
            hwnd: w.hwnd,
            pid: w.pid,
            exe: w.exe,
            game_name: verdict.name,
            score: verdict.score,
            fullscreen: w.fullscreen,
            certain: verdict.certain,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scans_this_machine_headlessly() {
        let mut d = GameDetector::new();
        let _ = d.find_best_game(None);
        let _ = d.is_certain_process(std::process::id());
    }
    /// What the detector sees on this PC right now (read only):
    /// `cargo test -p lag-capture --release -- --ignored --nocapture print_live_candidates`
    #[test]
    #[ignore]
    fn print_live_candidates() {
        let mut d = GameDetector::new();
        for _ in 0..3 {
            let _ = d.candidates(None); // fill the GPU history (sustained load needs 3 samples)
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        let mut all = d.candidates(None);
        all.sort_by_key(|c| std::cmp::Reverse((c.certain, c.score)));
        println!("best: {:?}", all.first().map(|c| (&c.exe, c.certain, c.score)));
        for c in &all {
            println!(
                "  {} \"{}\" certain={} score={} fullscreen={}",
                c.exe, c.game_name, c.certain, c.score, c.fullscreen
            );
        }
    }
}
