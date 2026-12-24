//! The recorded screen, the counterpart of `wgc.rs`. On Linux there is one stream for as long as Lag records: the
//! desktop gives a screen, not windows, and asks the user for it. So a "source" here only takes the stream over.
use super::{
    gl::{Device, Frame, Texture},
    portal::{self, Permission, Refusal},
    several::Composer,
    stream::{FrameSink, Stream},
    x11,
};
use lag_core::{
    hardware::{get_available_monitors, screens_of, with_identity, MonitorInfo},
    screens::{self, arrange, in_pixels, Choice},
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::Duration,
};

/// Runs on the stream's thread; the frame is valid only during the call.
pub type FrameCallback = Box<dyn FnMut(&Frame, i64) + Send>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
#[derive(Default)]
struct Taker {
    who: u64,
    call: Option<FrameCallback>,
    /// The last frame that came while nobody took them: a still screen sends one frame and then none for minutes.
    waiting: Option<Texture>,
    /// Size of the first frame.
    size: Option<(u32, u32)>,
}
#[derive(Default)]
struct Shared {
    taker: Mutex<Taker>,
    arrived: Condvar,
    ended: AtomicBool,
}

/// Who sends the pictures.
enum Source {
    // the stream first: its thread must be gone before the permission is given back
    Portal(#[allow(dead_code)] Vec<Stream>, Permission),
    X11(#[allow(dead_code)] Vec<x11::Stream>),
}
/// Several screens before and after they become one picture.
#[derive(Default)]
struct Together {
    /// The first picture of each; they tell the real sizes.
    first: Vec<Option<Texture>>,
    /// The layout's part of each, with what draws them.
    drawn: Option<(Composer, Vec<Option<usize>>)>,
}
pub struct Screen {
    source: Source,
    shared: Arc<Shared>,
    pub width: u32,
    pub height: u32,
}
impl Screen {
    /// Asks for the screen (see `Permission::ask`) and waits for its first frame. `several`: for all that the user
    /// gives, in one picture.
    pub fn open(
        device: &Device,
        cursor: bool,
        max_fps: i32,
        several: Option<&Choice>,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Self, Refusal> {
        let permission = match Permission::ask(cursor, several.is_some(), wanted) {
            Err(Refusal::Failed(e)) if x11::is_session() => {
                log::info!("[screen] {e}: asking the X server instead.");
                None
            }
            asked => Some(asked?),
        };
        let shared = Arc::new(Shared::default());
        let to = shared.clone();
        let deliver = Arc::new(move |frame: &Frame| {
            let mut taker = lock(&to.taker);
            if let Some(call) = &mut taker.call {
                return call(frame, 0);
            }
            match frame.copy() {
                Ok(copy) => taker.waiting = Some(copy),
                Err(e) => log::info!("[screen] {e}"),
            }
            taker.size.get_or_insert((frame.part[2], frame.part[3]));
            to.arrived.notify_all();
        });
        let closed = || {
            let to = shared.clone();
            Box::new(move || {
                to.ended.store(true, Ordering::Release);
                to.arrived.notify_all();
            })
        };
        let known = known_screens(permission.as_ref(), several);
        let together = Arc::new((Mutex::new(Together::default()), Condvar::new()));
        lock(&together.0).first.resize_with(known.len(), || None);
        let sink = |i: usize| -> FrameSink {
            let deliver = deliver.clone();
            if known.len() == 1 {
                return Box::new(move |frame: &Frame| deliver(frame));
            }
            let together = together.clone();
            Box::new(move |frame: &Frame| {
                let mut all = lock(&together.0);
                let Some((composer, parts)) = &mut all.drawn else {
                    match frame.copy() {
                        Ok(copy) => all.first[i] = Some(copy),
                        Err(e) => log::info!("[screen] {e}"),
                    }
                    return together.1.notify_all();
                };
                match parts[i].map(|part| composer.draw(part, frame)) {
                    Some(Ok(whole)) => deliver(whole),
                    Some(Err(e)) => log::info!("[screen] {e}"),
                    None => {}
                }
            })
        };
        let source = match permission {
            Some(permission) => {
                let mut streams = Vec::new();
                for (i, screen) in permission.screens.iter().enumerate() {
                    let stream =
                        Stream::open(device, Some(permission.pipewire()?), screen.node, max_fps, sink(i), closed());
                    streams.push(stream.map_err(Refusal::Failed)?);
                }
                Source::Portal(streams, permission)
            }
            None => {
                let open = |(i, screen): (usize, &screens::Screen)| {
                    let part = (screen.x as i16, screen.y as i16, screen.width as u16, screen.height as u16);
                    // the main one is found by the reader itself
                    let part = several.is_some().then_some(part).filter(|p| p.2 > 0);
                    x11::Stream::open(device, cursor, part, max_fps, sink(i), closed())
                };
                let streams: Result<Vec<_>, String> = known.iter().enumerate().map(open).collect();
                Source::X11(streams.map_err(Refusal::Failed)?)
            }
        };
        if let (Some(choice), true) = (several, known.len() > 1) {
            let mut all = lock(&together.0);
            let coming =
                |t: &mut Together| t.first.iter().any(Option::is_none) && !shared.ended.load(Ordering::Acquire);
            all = together
                .1
                .wait_timeout_while(all, Duration::from_secs(5), coming)
                .unwrap_or_else(|e| e.into_inner())
                .0;
            let whole = all.put_together(device, known, choice).map_err(Refusal::Failed)?;
            drop(all);
            deliver(&whole);
        }
        let waiting = |t: &mut Taker| t.size.is_none() && !shared.ended.load(Ordering::Acquire);
        let taker = lock(&shared.taker);
        let (taker, _) = shared
            .arrived
            .wait_timeout_while(taker, Duration::from_secs(5), waiting)
            .unwrap_or_else(|e| e.into_inner());
        let size = taker.size;
        drop(taker);
        let (width, height) =
            size.ok_or_else(|| Refusal::Failed("the desktop sends no picture of the screen".into()))?;
        let (n, through) = match &source {
            Source::X11(streams) => (streams.len(), "X server"),
            Source::Portal(streams, _) => (streams.len(), "desktop's portal"),
        };
        log::info!("[screen] recording {width}x{height} ({n} screens) through the {through}.");
        Ok(Self { source, shared, width, height })
    }
    /// The user ended the recording from the desktop's own indicator.
    pub fn was_taken_back(&self) -> bool {
        matches!(&self.source, Source::Portal(_, permission) if !permission.is_valid())
    }
    /// False once the user or the desktop ended it: a new `open` is needed.
    pub fn is_live(&self) -> bool {
        !self.was_taken_back() && !self.shared.ended.load(Ordering::Acquire)
    }
}

/// The screens that are to be recorded, as far as the desktop describes them; their numbers are those of the streams.
fn known_screens(permission: Option<&Permission>, several: Option<&Choice>) -> Vec<screens::Screen> {
    if let Some(permission) = permission {
        let monitors = if several.is_some() { get_available_monitors() } else { Vec::new() };
        return shared_screens(&permission.screens, &monitors);
    }
    let mut found = if several.is_some() { screens_of(&with_identity(x11::monitors().unwrap_or_default())) } else { Vec::new() };
    if let Some(choice) = several {
        found.retain(|s| !choice.left_out.contains(&s.id));
    }
    if found.is_empty() {
        found.push(screens::Screen::default());
    }
    found
}
/// The portal numbers what it shares; the layout knows the monitors by their names. They are the same where they stand
/// at the same place, or are the only ones of their size.
fn shared_screens(shared: &[portal::Shared], monitors: &[MonitorInfo]) -> Vec<screens::Screen> {
    let named = screens_of(monitors);
    let on_desk = |m: &MonitorInfo| if m.on_desk.0 > 0 { m.on_desk } else { (m.width, m.height) };
    let mut free: Vec<usize> = (0..monitors.len()).collect();
    let mut take = |fits: &dyn Fn(&MonitorInfo) -> bool| {
        let mut fitting = free.iter().enumerate().filter(|(_, m)| fits(&monitors[**m]));
        let (at, _) = fitting.next().filter(|_| fitting.next().is_none())?;
        Some(named[free.remove(at)].id.clone())
    };
    let screen = |(i, s): (usize, &portal::Shared)| {
        let ((x, y), (width, height)) = (s.position.unwrap_or_default(), s.size.unwrap_or_default());
        let (width, height) = (width.max(0) as u32, height.max(0) as u32);
        let place = |m: &MonitorInfo| s.position == Some((m.x, m.y)) && on_desk(m) == (width, height);
        let id = take(&place).or_else(|| take(&|m| on_desk(m) == (width, height))).unwrap_or_else(|| i.to_string());
        screens::Screen { id, x, y, width, height, is_primary: i == 0 }
    };
    shared.iter().enumerate().map(screen).collect()
}
impl Together {
    /// The first pictures become one; from here on each new one is drawn into it.
    fn put_together(
        &mut self,
        device: &Device,
        mut screens: Vec<screens::Screen>,
        choice: &Choice,
    ) -> Result<Texture, String> {
        let sizes: Vec<_> = self.first.iter().map(|f| f.as_ref().map(|f| f.shown())).collect();
        in_pixels(&mut screens, &sizes);
        let layout = arrange(&screens, choice).ok_or("the desktop sends no picture of the screens")?;
        let mut composer = Composer::new(device, &layout)?;
        let mut parts = vec![None; screens.len()];
        for (part, of) in layout.parts.iter().enumerate() {
            parts[of.screen] = Some(part);
            if let Some(first) = &self.first[of.screen] {
                composer.draw(part, first)?;
            }
        }
        let whole = composer.picture().copy()?;
        self.first.clear();
        self.drawn = Some((composer, parts));
        Ok(whole)
    }
}

/// Takes the frames of a screen until it is stopped or another one takes them.
pub struct Capture {
    screen: Arc<Screen>,
    who: u64,
}
impl Capture {
    pub fn start(screen: &Arc<Screen>, mut on_frame: FrameCallback) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let who = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut taker = lock(&screen.shared.taker);
        if let Some(frame) = taker.waiting.take() {
            on_frame(&frame, 0);
        }
        taker.who = who;
        taker.call = Some(on_frame);
        drop(taker);
        Self { screen: screen.clone(), who }
    }
    /// No frame arrives after this.
    pub fn stop(&mut self) {
        let mut taker = lock(&self.screen.shared.taker);
        if taker.who == self.who {
            taker.call = None;
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_screens_get_the_monitors_names() {
        let monitor = |name: &str, x, size: (u32, u32), on_desk| MonitorInfo {
            device_name: name.into(),
            x,
            width: size.0,
            height: size.1,
            on_desk,
            ..Default::default()
        };
        let desk = [
            monitor("DP-1", 0, (3840, 2160), (1920, 1080)),
            monitor("DP-2", 1920, (1920, 1080), (1920, 1080)),
            monitor("DP-3", 3840, (2560, 1440), (2560, 1440)),
        ];
        let shared = |x, size| portal::Shared { node: 1, position: x, size };
        let names = |of: &[portal::Shared]| shared_screens(of, &desk).into_iter().map(|s| s.id).collect::<Vec<_>>();
        // in the order the user chose them
        let (first, second) = (shared(Some((1920, 0)), Some((1920, 1080))), shared(Some((0, 0)), Some((1920, 1080))));
        assert_eq!(names(&[first, second]), ["DP-2", "DP-1"]);
        // without a place: only what cannot be mistaken
        let (large, small) = (shared(None, Some((2560, 1440))), shared(None, Some((1920, 1080))));
        assert_eq!(names(&[small, large, shared(None, None)]), ["0", "DP-3", "2"]);
    }
}
