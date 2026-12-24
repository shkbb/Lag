//! Linux: the desktop gives Lag one screen, picked by the user in the desktop's own question, for as long as Lag
//! records. Which game runs is known from its process, and a game is recorded as the screen it is on: programs may
//! not look at each other's windows here. A game's "window" is therefore its process.
use crate::engine::{Access, EngineOptions};
use crate::linux::{
    portal::Refusal,
    screen::{Capture as Frames, Screen},
};
use crate::overlay::{OverlayCompositor, OverlayOptions};
use crate::{Device, Frame};
use lag_audio::sessions;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

pub(super) use crate::linux::screen::FrameCallback;
pub(super) type Capture = Frames;
pub(super) const CAPTURE_NAME: &str = "portal";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CaptureTarget {
    Window(isize),
    Monitor(isize),
}

pub(crate) fn is_supported() -> bool {
    crate::linux::stream::is_available() || crate::linux::x11::is_session()
}
pub(super) fn prepare() {}
pub(super) fn device(adapter_index: i32, _monitor: Option<&str>) -> Result<Device, String> {
    Device::for_screen(adapter_index)
}
/// Needs rights that an ordinary program does not have.
pub(super) fn set_high_priority(_: bool) {}

/// When to ask the desktop for a screen again.
#[derive(Default, Clone, Copy)]
enum Ask {
    #[default]
    Now,
    /// It could not give one.
    Later(Instant),
    /// The user said no or ended the recording there: not before they start it again.
    AfterStart,
}
#[derive(Default)]
struct Held {
    screen: Option<Arc<Screen>>,
    /// How the screens were to be laid out when it was opened.
    several: Option<lag_core::screens::Choice>,
    ask: Ask,
}
#[derive(Default)]
pub(super) struct Desktop {
    held: Mutex<Held>,
    /// Since when the desktop has been asked. Apart from `held`, which is busy while the question is open.
    asked: Mutex<Option<Instant>>,
    refused: AtomicBool,
    /// The last answer was no screen at all.
    failed: AtomicBool,
}
impl Desktop {
    pub(super) fn new() -> Self {
        Self::default()
    }
    pub(super) fn start(&self) {
        self.refused.store(false, Ordering::Release);
        self.failed.store(false, Ordering::Release);
        super::lock(&self.held).ask = Ask::Now;
    }
    pub(super) fn access(&self) -> Access {
        // a permission given before comes at once, without a question
        const AT_ONCE: Duration = Duration::from_millis(700);
        match *super::lock(&self.asked) {
            _ if self.refused.load(Ordering::Acquire) => Access::Refused,
            Some(since) if since.elapsed() > AT_ONCE => Access::Asking,
            _ if self.failed.load(Ordering::Acquire) => Access::Unavailable,
            _ => Access::Given,
        }
    }
    /// The desktop stops showing that the screen is recorded.
    pub(super) fn release(&self) {
        super::lock(&self.held).screen = None;
    }
    pub(super) fn is_lost(&self) -> bool {
        super::lock(&self.held).screen.as_ref().is_some_and(|s| !s.is_live())
    }
    /// The screen in use, or a new one: the desktop may ask the user, for as long as `wanted`.
    fn screen(&self, device: &Device, opts: &EngineOptions, wanted: &dyn Fn() -> bool) -> Option<Arc<Screen>> {
        let mut held = super::lock(&self.held);
        match held.screen.take() {
            Some(screen) if screen.is_live() && held.several == opts.screens => {
                held.screen = Some(screen.clone());
                return Some(screen);
            }
            Some(screen) if screen.was_taken_back() => {
                self.refused.store(true, Ordering::Release);
                held.ask = Ask::AfterStart;
            }
            _ => {}
        }
        match held.ask {
            Ask::AfterStart => return None,
            Ask::Later(at) if Instant::now() < at => return None,
            _ => {}
        }
        *super::lock(&self.asked) = Some(Instant::now());
        let opened = Screen::open(device, opts.capture_cursor, opts.max_fps, opts.screens.as_ref(), wanted);
        *super::lock(&self.asked) = None;
        match opened {
            Ok(screen) => {
                self.failed.store(false, Ordering::Release);
                held.ask = Ask::Now;
                held.screen = Some(Arc::new(screen));
                held.several = opts.screens.clone();
            }
            // stopped while the question was open: nobody refused anything
            Err(Refusal::Refused) if !wanted() => {}
            Err(e) => {
                log::info!("[VfrReplayEngine] no screen to record: {e}");
                let later = Ask::Later(Instant::now() + Duration::from_secs(15));
                self.refused.store(e == Refusal::Refused, Ordering::Release);
                self.failed.store(e != Refusal::Refused, Ordering::Release);
                held.ask = if e == Refusal::Refused { Ask::AfterStart } else { later };
            }
        }
        held.screen.clone()
    }
    /// The screen to record; which one, the user picked in the desktop's question.
    pub(super) fn monitor(
        &self,
        _: Option<&str>,
        device: &Device,
        opts: &EngineOptions,
        wanted: &dyn Fn() -> bool,
    ) -> Option<(isize, i32, i32, String)> {
        let screen = self.screen(device, opts, wanted)?;
        Some((0, screen.width as i32, screen.height as i32, "screen".into()))
    }
    pub(super) fn window_size(
        &self,
        _: isize,
        device: &Device,
        opts: &EngineOptions,
        wanted: &dyn Fn() -> bool,
    ) -> Option<(i32, i32)> {
        self.screen(device, opts, wanted).map(|s| (s.width as i32, s.height as i32))
    }
    pub(super) fn light(&self, _: CaptureTarget, _: &EngineOptions) -> Option<crate::hdr::Screen> {
        None
    }
    pub(super) fn capture(
        &self,
        _: CaptureTarget,
        _: &Device,
        _: &EngineOptions,
        on_frame: FrameCallback,
    ) -> Result<Capture, String> {
        let screen = super::lock(&self.held).screen.clone().ok_or("no screen")?;
        Ok(Capture::start(&screen, on_frame))
    }
}

pub(super) struct Overlay(OverlayCompositor);
impl Overlay {
    pub(super) fn new(device: &Device, options: OverlayOptions) -> Result<Self, String> {
        OverlayCompositor::new(device, options).map(Self)
    }
    pub(super) fn compose(&mut self, frame: &Frame, _white: f32) -> Result<Option<Arc<Frame>>, String> {
        self.0.compose(frame)
    }
}

pub(super) fn monitor_of_window(_: isize) -> isize {
    0
}
/// Not told to programs: a game that runs counts as the one in front.
pub(super) fn foreground() -> Option<isize> {
    None
}
pub(super) fn watch_foreground(_: impl Fn(isize) -> bool + Send + 'static) {}

pub(super) fn is_window(process: isize) -> bool {
    is_process_alive(window_pid(process))
}
pub(super) fn window_pid(process: isize) -> u32 {
    process.try_into().unwrap_or(0)
}
pub(super) fn is_process_alive(pid: u32) -> bool {
    pid != 0 && sessions::stat(pid).is_some()
}
pub(super) fn process_exe_name(pid: u32) -> Option<String> {
    sessions::program_name(pid)
}
