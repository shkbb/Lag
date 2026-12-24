//! Keeps the captured audio on what is recorded NOW (no C# counterpart: C# picked the processes once per session).
//!
//! The picture of a session moves between the desktop and games without a new session, and games and apps restart
//! with a new PID. A process loopback is bound to one process for ever, so with sources picked once the sound of
//! the game was gone after its first restart until the recording was restarted (2026-12-21: three saved clips in a
//! row with a silent game track). Here one thread owns the captures: it compares what should be heard with what is
//! open, once a second and at once when the engine names another game, and reopens only what differs. Encoders,
//! clock, microphone and rings never notice; every source only feeds its own queue of the mixer.
use crate::{health::Guard, AudioSourceOptions, Result};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

mod captures;

pub(crate) type Queue = Arc<Mutex<VecDeque<f32>>>;
/// More than this in a queue (1 s) = nobody reads it: new samples are dropped.
const QUEUE_MAX: usize = 96_000;
const TICK: Duration = Duration::from_secs(1);
/// How often an app that is not running is looked for.
const FIND_EVERY: Duration = Duration::from_secs(3);
const RETRY_MAX: Duration = Duration::from_secs(30);

/// A process, not just its number: Windows gives the PID of a dead process to a new one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProcessId {
    pub pid: u32,
    /// Creation time; 0 = Windows would not tell (a protected process).
    pub created: u64,
}
impl PartialEq for ProcessId {
    fn eq(&self, o: &Self) -> bool {
        self.pid == o.pid && (self.created == o.created || self.created == 0 || o.created == 0)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Source {
    Process(ProcessId),
    System,
}

/// What the router needs from the OS (tests put fake processes here).
pub(crate) trait Backend {
    type Live;
    /// Held by the router's thread for as long as it works (Windows: its COM apartment).
    type Scope;
    fn enter(&mut self) -> Result<Self::Scope>;
    /// The running process with this PID, None when there is none.
    fn process(&mut self, pid: u32) -> Option<ProcessId>;
    fn find(&mut self, exe: &str) -> Option<u32>;
    fn open(&mut self, source: Source, gain: f32, queue: &Queue) -> Result<Self::Live>;
    /// The loudest captured sample since the last call.
    fn heard(&mut self, live: &Self::Live) -> f32;
    fn reopen(&mut self, live: &Self::Live);
    /// The OS' own meters by PID, the only proof that a silent capture is missing something.
    fn system_peaks(&mut self) -> Option<HashMap<u32, f32>>;
}

enum Role {
    Game,
    System,
    App(String),
}
struct Slot<L> {
    role: Role,
    label: String,
    gain: f32,
    queue: Queue,
    live: Option<(Source, L)>,
    guard: Guard,
    /// The source that could not be opened, how often in a row, and when it is tried again.
    failed: Option<Source>,
    failures: u32,
    retry_at: Option<Instant>,
    /// When an app that is not running may be looked for again.
    find_at: Option<Instant>,
}

pub(crate) struct Router<B: Backend> {
    backend: B,
    options: AudioSourceOptions,
    slots: Vec<Slot<B::Live>>,
    ticks: u32,
}

/// Fixed slots; the apps follow.
const GAME: usize = 0;
const SYSTEM: usize = 1;

/// The queues in slot order and the separate track of each: 0 = the game (and all else), 1 = Discord.
pub(crate) struct Layout {
    pub queues: Vec<Queue>,
    pub stems: Vec<usize>,
}

pub(crate) fn is_discord(exe: &str) -> bool {
    exe.eq_ignore_ascii_case("discord") || exe.eq_ignore_ascii_case("discord.exe")
}

impl<B: Backend> Router<B> {
    pub fn new(options: AudioSourceOptions, backend: B) -> Self {
        let slot = |role, label: String, gain: f32| Slot {
            role,
            label,
            gain,
            queue: Queue::default(),
            live: None,
            guard: Guard::default(),
            failed: None,
            failures: 0,
            retry_at: None,
            find_at: None,
        };
        let mut slots = vec![
            slot(Role::Game, "game audio".into(), options.game_volume),
            slot(Role::System, "system audio".into(), options.system_volume.max(0.)),
        ];
        slots.extend(options.apps.iter().map(|(exe, gain)| slot(Role::App(exe.clone()), format!("app {exe}"), *gain)));
        Self { backend, options, slots, ticks: 0 }
    }

    pub fn layout(&self) -> Layout {
        Layout {
            queues: self.slots.iter().map(|s| s.queue.clone()).collect(),
            stems: self.slots.iter().map(|s| matches!(&s.role, Role::App(e) if is_discord(e)) as usize).collect(),
        }
    }

    /// Opens, moves and closes captures so that they match `game_pid` (0 = the desktop is recorded).
    pub fn sync(&mut self, game_pid: u32, now: Instant) {
        let apps_mode = if self.options.by_target { game_pid != 0 } else { self.options.apps_mode };
        let game =
            (apps_mode && self.options.game_enabled && game_pid != 0).then(|| self.backend.process(game_pid)).flatten();
        // One process is heard once, also when the game itself is in the list of apps.
        let mut taken: HashSet<u32> = game.iter().map(|p| p.pid).collect();
        // From the desktop to a game: stop the PC's sound first, or the game is heard twice for a moment.
        let new_game = game.is_some_and(|p| self.slots[GAME].failed != Some(Source::Process(p)));
        if new_game && self.slots[GAME].live.is_none() {
            self.set(SYSTEM, None, now);
        }
        for i in 0..self.slots.len() {
            let want = match &self.slots[i].role {
                Role::System => continue, // last: it depends on the others
                Role::Game => game,
                Role::App(_) if !apps_mode => None,
                Role::App(exe) => {
                    let exe = exe.clone();
                    self.app_process(i, &exe, now).filter(|p| taken.insert(p.pid))
                }
            };
            self.set(i, want.map(Source::Process), now);
        }
        // Everything the PC plays: when that is what is chosen, or when none of the chosen programs can be
        // captured. Never against the switch of the owner.
        let nothing = !apps_mode || self.slots.iter().all(|s| s.live.is_none() || matches!(s.role, Role::System));
        self.set(SYSTEM, (self.options.system_enabled && nothing).then_some(Source::System), now);
    }

    /// The process of a chosen app: the captured one while it lives, else the one that runs now.
    fn app_process(&mut self, i: usize, exe: &str, now: Instant) -> Option<ProcessId> {
        if let Some((Source::Process(p), _)) = self.slots[i].live {
            if self.backend.process(p.pid) == Some(p) {
                return Some(p);
            }
        }
        if self.slots[i].find_at.is_some_and(|t| now < t) {
            return None;
        }
        let found = self.backend.find(exe).and_then(|pid| self.backend.process(pid));
        let slot = &mut self.slots[i];
        if found.is_none() && slot.find_at.is_none() {
            log::info!("[WasapiAudioSource] app '{exe}' not running — waiting for it.");
        }
        slot.find_at = found.is_none().then_some(now + FIND_EVERY);
        found
    }

    fn set(&mut self, i: usize, want: Option<Source>, now: Instant) {
        let slot = &mut self.slots[i];
        let had = slot.live.as_ref().map(|l| l.0);
        if had == want {
            return;
        }
        if had.is_some() {
            // Closed (and joined) before the queue is emptied: not one sample of the old source is left.
            slot.live = None;
            slot.queue.lock().unwrap().clear();
            log::info!("[WasapiAudioSource] {} released: {}.", slot.label, name(had));
        }
        let Some(source) = want else { return };
        if slot.failed != want {
            slot.failed = None;
            slot.failures = 0;
            slot.retry_at = None;
        }
        if slot.retry_at.is_some_and(|t| now < t) {
            return;
        }
        match self.backend.open(source, slot.gain, &slot.queue) {
            Ok(live) => {
                slot.live = Some((source, live));
                slot.guard = Guard::default();
                slot.failed = None;
                log::info!("[WasapiAudioSource] {} capture: {} gain={:.2}.", slot.label, name(want), slot.gain);
            }
            Err(e) => {
                let wait = Duration::from_secs(1 << slot.failures.min(5)).min(RETRY_MAX);
                slot.failed = want;
                slot.failures += 1;
                slot.retry_at = Some(now + wait);
                log::warn!(
                    "[WasapiAudioSource] {} loopback failed ({}): {e} — again in {} s.",
                    slot.label,
                    name(want),
                    wait.as_secs()
                );
                if matches!(slot.role, Role::Game) && slot.gain > 0. && slot.failures == 3 {
                    crate::health::warn_game();
                }
            }
        }
    }

    /// Once a second: a capture that is silent while Windows' own meter shows sound is opened again.
    pub fn check(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        let mut heard = Vec::new();
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some((Source::Process(p), live)) = &slot.live {
                if slot.gain > 0. {
                    heard.push((i, p.pid, self.backend.heard(live)));
                }
            }
        }
        let silent = heard.iter().any(|h| h.2 <= crate::health::SILENT);
        let peaks = if silent { self.backend.system_peaks() } else { None };
        for (i, pid, pcm) in heard {
            let windows = peaks.as_ref().and_then(|p| p.get(&pid)).copied();
            let slot = &mut self.slots[i];
            if self.ticks.is_multiple_of(30) {
                log::info!("[AudioHealth] {} pid={pid} captured_peak={pcm:.5} windows_peak={windows:?}", slot.label);
            }
            if !slot.guard.tick(pcm, windows) {
                continue;
            }
            log::warn!(
                "[AudioHealth] {} pid={pid} Windows peak {windows:?}, silent loopback; reopening (next try in {} s at the earliest)",
                slot.label,
                slot.guard.wait()
            );
            if let Some((_, live)) = &slot.live {
                self.backend.reopen(live);
            }
            if matches!(slot.role, Role::Game) && !slot.guard.warned {
                crate::health::warn_game();
                slot.guard.warned = true;
            }
        }
    }
}

fn name(source: Option<Source>) -> String {
    match source {
        Some(Source::Process(p)) => format!("pid={}", p.pid),
        Some(Source::System) => "everything the PC plays".into(),
        None => "none".into(),
    }
}

fn push(queue: &Queue, samples: impl Iterator<Item = f32>) {
    let mut q = queue.lock().unwrap();
    if q.len() <= QUEUE_MAX {
        q.extend(samples);
    }
}

/// The router on its own thread: opening and joining the captures never blocks the engine.
pub(crate) struct RouterThread {
    game: Arc<AtomicU32>,
    wake: crossbeam_channel::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}
impl RouterThread {
    pub fn start(options: AudioSourceOptions, device: crate::options::DeviceChoice) -> Result<(Self, Layout)> {
        Self::start_on(options, captures::Os { device })
    }
    fn start_on<B: Backend + Send + 'static>(options: AudioSourceOptions, backend: B) -> Result<(Self, Layout)>
    where
        B::Live: Send,
    {
        let game = Arc::new(AtomicU32::new(options.game_pid));
        let router = Router::new(options, backend);
        let layout = router.layout();
        let (wake, rx) = crossbeam_channel::unbounded();
        let now_playing = game.clone();
        let thread = std::thread::Builder::new().name("AudioRouter".into()).spawn(move || {
            let mut router = router;
            let _scope = match router.backend.enter() {
                Ok(scope) => scope,
                Err(e) => {
                    log::error!("[WasapiAudioSource] no program audio: {e}");
                    return;
                }
            };
            let mut next = Instant::now() + TICK;
            loop {
                router.sync(now_playing.load(Ordering::Acquire), Instant::now());
                match rx.recv_deadline(next) {
                    Ok(true) => continue,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                        router.check();
                        next = Instant::now() + TICK;
                    }
                    Ok(false) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
        Ok((Self { game, wake, thread: Some(thread) }, layout))
    }
    /// The recorded game changed (0 = the desktop). Returns at once.
    pub fn set_game(&self, pid: u32) {
        if self.game.swap(pid, Ordering::AcqRel) != pid {
            let _ = self.wake.send(true);
        }
    }
}
impl Drop for RouterThread {
    fn drop(&mut self) {
        let _ = self.wake.send(false);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct World {
        /// PID -> (creation time, exe)
        processes: HashMap<u32, (u64, &'static str)>,
        broken: HashSet<u32>,
        open: Vec<String>,
        opened: usize,
        tries: usize,
    }
    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<World>>);
    struct Capture(Fake, String, Queue);
    impl Drop for Capture {
        fn drop(&mut self) {
            // the last packet of a stream that is being closed
            self.2.lock().unwrap().extend([0.5; 64]);
            self.0 .0.borrow_mut().open.retain(|o| *o != self.1);
        }
    }
    impl Backend for Fake {
        type Live = Capture;
        type Scope = ();
        fn enter(&mut self) -> Result<()> {
            Ok(())
        }
        fn process(&mut self, pid: u32) -> Option<ProcessId> {
            self.0.borrow().processes.get(&pid).map(|p| ProcessId { pid, created: p.0 })
        }
        fn find(&mut self, exe: &str) -> Option<u32> {
            self.0.borrow().processes.iter().find(|(_, p)| p.1 == exe).map(|p| *p.0)
        }
        fn open(&mut self, source: Source, _: f32, queue: &Queue) -> Result<Capture> {
            let mut w = self.0.borrow_mut();
            w.tries += 1;
            let id = match source {
                Source::Process(p) if w.broken.contains(&p.pid) => return Err(crate::AudioError("broken".into())),
                Source::Process(p) => format!("{}@{}", p.pid, p.created),
                Source::System => "system".into(),
            };
            w.open.push(id.clone());
            w.opened += 1;
            drop(w);
            Ok(Capture(self.clone(), id, queue.clone()))
        }
        fn heard(&mut self, _: &Capture) -> f32 {
            0.
        }
        fn reopen(&mut self, _: &Capture) {}
        fn system_peaks(&mut self) -> Option<HashMap<u32, f32>> {
            None
        }
    }
    struct Bench {
        world: Fake,
        router: Router<Fake>,
        now: Instant,
    }
    impl Bench {
        fn new(options: AudioSourceOptions) -> Self {
            let world = Fake::default();
            Self { router: Router::new(options, world.clone()), world, now: Instant::now() }
        }
        fn run(&self, pid: u32, created: u64, exe: &'static str) {
            self.world.0.borrow_mut().processes.insert(pid, (created, exe));
        }
        fn kill(&self, pid: u32) {
            self.world.0.borrow_mut().processes.remove(&pid);
        }
        /// What is captured after `seconds` with this game recorded.
        fn after(&mut self, seconds: u64, game: u32) -> Vec<String> {
            for _ in 0..seconds.max(1) {
                self.now += Duration::from_secs(u64::from(seconds > 0));
                self.router.sync(game, self.now);
            }
            let mut open = self.world.0.borrow().open.clone();
            open.sort();
            open
        }
    }
    fn owner() -> AudioSourceOptions {
        AudioSourceOptions {
            by_target: true,
            apps: vec![("Discord.exe".into(), 1.)],
            system_enabled: false,
            ..Default::default()
        }
    }

    #[test]
    fn sound_follows_games_through_the_desktop_and_restarts() {
        let mut b = Bench::new(owner());
        b.run(50, 1, "Discord.exe");
        assert!(b.after(0, 0).is_empty(), "the desktop with system audio off is silent");
        b.run(3908, 10, "witcher3.exe");
        assert_eq!(b.after(0, 3908), ["3908@10", "50@1"], "at once, not at the next second");
        b.kill(3908);
        assert!(b.after(0, 0).is_empty());
        b.run(777, 20, "cs2.exe");
        assert_eq!(b.after(0, 777), ["50@1", "777@20"]);
        b.kill(777);
        b.after(0, 0);
        b.run(4100, 30, "witcher3.exe");
        assert_eq!(b.after(0, 4100), ["4100@30", "50@1"], "the same game with a new PID");
        // straight from one game to another, and the PID of a dead game given to a new one
        b.run(777, 40, "cs2.exe");
        assert_eq!(b.after(0, 777), ["50@1", "777@40"]);
        b.run(777, 41, "cs2.exe");
        assert_eq!(b.after(0, 777), ["50@1", "777@41"]);
    }

    #[test]
    fn a_long_session_and_alt_tab_open_nothing_again() {
        let mut b = Bench::new(owner());
        b.run(50, 1, "Discord.exe");
        b.run(777, 20, "cs2.exe");
        b.after(3600, 777); // Alt+Tab changes the picture only: the engine keeps naming the same game
        assert_eq!(b.world.0.borrow().opened, 2);
    }

    #[test]
    fn nothing_of_the_old_game_is_left_in_the_queue() {
        let mut b = Bench::new(owner());
        b.run(1, 1, "a.exe");
        b.run(2, 2, "b.exe");
        b.after(0, 1);
        let queue = b.router.layout().queues[GAME].clone();
        queue.lock().unwrap().extend([0.25; 5000]);
        b.after(0, 2);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn apps_may_start_late_and_restart() {
        let mut b = Bench::new(owner());
        b.run(777, 20, "cs2.exe");
        assert_eq!(b.after(0, 777), ["777@20"]);
        b.run(60, 30, "Discord.exe");
        assert_eq!(b.after(4, 777), ["60@30", "777@20"]);
        b.kill(60);
        assert_eq!(b.after(1, 777), ["777@20"]);
        b.run(61, 40, "Discord.exe");
        assert_eq!(b.after(4, 777), ["61@40", "777@20"]);
    }

    #[test]
    fn the_desktop_plays_everything_only_when_that_is_switched_on() {
        let mut b = Bench::new(AudioSourceOptions { system_enabled: true, ..owner() });
        b.run(50, 1, "Discord.exe");
        assert_eq!(b.after(0, 0), ["system"]);
        b.run(777, 20, "cs2.exe");
        assert_eq!(b.after(0, 777), ["50@1", "777@20"]);
        assert_eq!(b.after(0, 0), ["system"]);
        // never instead of the chosen programs when it is off
        let mut b = Bench::new(owner());
        b.run(777, 20, "cs2.exe");
        b.world.0.borrow_mut().broken.insert(777);
        assert!(b.after(60, 777).is_empty());
    }

    #[test]
    fn a_capture_that_cannot_open_is_tried_again_ever_slower() {
        let mut b = Bench::new(AudioSourceOptions { system_enabled: true, apps: vec![], ..owner() });
        b.run(777, 20, "cs2.exe");
        b.world.0.borrow_mut().broken.insert(777);
        assert_eq!(b.after(0, 777), ["system"], "better everything than silence, as before");
        b.after(300, 777);
        let tries = b.world.0.borrow().tries;
        assert!((8..20).contains(&tries), "{tries}");
        assert_eq!(b.world.0.borrow().opened, 1, "the system capture is not disturbed by the retries");
        // another game does not wait for the pause of the broken one
        b.run(888, 30, "witcher3.exe");
        assert_eq!(b.after(0, 888), ["888@30"]);
        b.world.0.borrow_mut().broken.clear();
        assert_eq!(b.after(0, 777), ["777@20"]);
    }

    #[test]
    fn a_game_in_the_list_of_apps_is_heard_once() {
        let mut b = Bench::new(AudioSourceOptions { apps: vec![("cs2.exe".into(), 1.)], ..owner() });
        b.run(777, 20, "cs2.exe");
        assert_eq!(b.after(5, 777), ["777@20"]);
    }

    #[test]
    fn discord_has_its_own_track() {
        let apps = vec![("Spotify.exe".into(), 1.), ("discord".into(), 1.)];
        let r = Router::new(AudioSourceOptions { apps, ..owner() }, Fake::default());
        assert_eq!(r.layout().stems, [0, 0, 0, 1]);
    }
}
