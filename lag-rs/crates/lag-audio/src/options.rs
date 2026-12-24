//! What a recording session should hear: plain data, the same on every OS.
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};

#[derive(Clone, Debug)]
pub struct AudioSourceOptions {
    /// None = default communications mic; Some("") = disabled.
    pub microphone_id: Option<String>,
    /// Record the game + the chosen apps instead of everything the PC plays.
    pub apps_mode: bool,
    /// apps_mode follows what is recorded: a game = the apps, the desktop = everything.
    pub by_target: bool,
    pub apps: Vec<(String, f32)>,
    pub system_enabled: bool,
    pub system_volume: f32,
    pub mic_mono: bool,
    pub game_pid: u32,
    pub game_volume: f32,
    pub game_enabled: bool,
    pub system_device_id: Option<String>,
}
impl Default for AudioSourceOptions {
    fn default() -> Self {
        Self {
            microphone_id: None,
            apps_mode: false,
            by_target: false,
            apps: Vec::new(),
            system_enabled: true,
            system_volume: 1.,
            mic_mono: false,
            game_pid: 0,
            game_volume: 1.,
            game_enabled: true,
            system_device_id: None,
        }
    }
}

/// The device the owner chose, which may change while it is being captured (the strip over the game, Settings):
/// whoever captures it looks here and moves over, the recording goes on.
/// None or "" = Windows' default; for a microphone Some("") = none at all.
#[derive(Clone, Default)]
pub(crate) struct DeviceChoice(Arc<(Mutex<Option<String>>, AtomicU32)>);
impl DeviceChoice {
    pub fn new(id: Option<String>) -> Self {
        Self(Arc::new((Mutex::new(id), AtomicU32::new(0))))
    }
    pub fn id(&self) -> Option<String> {
        self.0 .0.lock().unwrap().clone()
    }
    /// Another number = another device was chosen since.
    pub fn changes(&self) -> u32 {
        self.0 .1.load(Ordering::Acquire)
    }
    /// True when that is another choice than before.
    pub fn set(&self, id: Option<String>) -> bool {
        let mut now = self.0 .0.lock().unwrap();
        if *now == id {
            return false;
        }
        *now = id;
        self.0 .1.fetch_add(1, Ordering::AcqRel);
        true
    }
}

/// A capture that can be switched on and off while the recording runs. Opening may take seconds (a sleeping
/// headset), so it never happens on the caller's thread; the last wish wins however fast they come.
pub(crate) struct Switch<T> {
    live: Arc<Mutex<Option<T>>>,
    on: Arc<Mutex<Wish>>,
    open: Arc<dyn Fn() -> Option<T> + Send + Sync>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}
#[derive(Clone, Copy, PartialEq)]
enum Wish {
    Off,
    On,
    /// the recording ends: nothing is opened any more
    Closed,
}
impl<T: Send + 'static> Switch<T> {
    /// Off until told otherwise.
    pub fn new(open: impl Fn() -> Option<T> + Send + Sync + 'static) -> Self {
        Self {
            live: Arc::default(),
            on: Arc::new(Mutex::new(Wish::Off)),
            open: Arc::new(open),
            worker: Mutex::default(),
        }
    }
    /// Opens it right here: a recording starts with everything it should hear.
    pub fn open_now(&self) {
        *self.on.lock().unwrap() = Wish::On;
        *self.live.lock().unwrap() = (self.open)();
    }
    /// Returns at once.
    pub fn set(&self, on: bool) {
        {
            let mut wish = self.on.lock().unwrap();
            if *wish == Wish::Closed {
                return;
            }
            *wish = if on { Wish::On } else { Wish::Off };
        }
        let (live, wish, open) = (self.live.clone(), self.on.clone(), self.open.clone());
        let mut worker = self.worker.lock().unwrap();
        let before = worker.take();
        *worker = std::thread::Builder::new()
            .name("AudioSwitch".into())
            .spawn(move || {
                if let Some(t) = before {
                    let _ = t.join();
                }
                let mut live = live.lock().unwrap();
                let want = *wish.lock().unwrap();
                match (want, live.is_some()) {
                    (Wish::On, false) => *live = open(),
                    (Wish::Off, true) => *live = None,
                    _ => {}
                }
            })
            .map_err(|e| log::warn!("[WasapiAudioSource] could not switch the microphone: {e}"))
            .ok();
    }
    /// Closed for good; nothing of it runs any more when this returns.
    pub fn close(&self) {
        *self.on.lock().unwrap() = Wish::Closed;
        if let Some(t) = self.worker.lock().unwrap().take() {
            let _ = t.join();
        }
        *self.live.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn a_choice_counts_only_real_changes() {
        let c = DeviceChoice::new(None);
        let same = c.clone();
        assert!(!c.set(None));
        assert_eq!(same.changes(), 0);
        assert!(c.set(Some("headset".into())));
        assert_eq!((same.id().as_deref(), same.changes()), (Some("headset"), 1));
    }
    #[test]
    fn the_last_wish_wins_and_nothing_opens_after_the_end() {
        struct Live(Arc<AtomicU32>);
        impl Drop for Live {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let (count, opened) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (c, o) = (count.clone(), opened.clone());
        let s = Switch::new(move || {
            std::thread::sleep(Duration::from_millis(20));
            o.fetch_add(1, Ordering::AcqRel);
            c.fetch_add(1, Ordering::AcqRel);
            Some(Live(c.clone()))
        });
        assert_eq!(opened.load(Ordering::Acquire), 0, "off at the start: nothing is opened");
        for on in [true, false, true, false, true] {
            s.set(on);
        }
        let settle = |s: &Switch<Live>| s.worker.lock().unwrap().take().unwrap().join().unwrap();
        settle(&s);
        assert_eq!(count.load(Ordering::Acquire), 1);
        s.set(true);
        settle(&s);
        assert_eq!(count.load(Ordering::Acquire), 1, "on already: not opened twice");
        s.set(false);
        settle(&s);
        assert_eq!(count.load(Ordering::Acquire), 0);
        s.set(true);
        s.close();
        s.set(true);
        assert_eq!(count.load(Ordering::Acquire), 0, "nothing runs after the end");
    }
}
