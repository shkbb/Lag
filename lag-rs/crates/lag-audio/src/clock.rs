//! Mirrors VfrReplayEngine.cs EngineNowUs: QPC session origin minus paused duration.
use std::sync::RwLock;
#[cfg(windows)]
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
#[cfg(windows)]
pub fn qpc() -> i64 {
    let mut v = 0;
    unsafe {
        QueryPerformanceCounter(&mut v).expect("QPC");
    }
    v
}
#[cfg(windows)]
pub fn qpc_frequency() -> i64 {
    static F: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0;
        unsafe {
            QueryPerformanceFrequency(&mut f).expect("QPC frequency");
        }
        f
    })
}
/// Linux: CLOCK_MONOTONIC, the clock PipeWire stamps its buffers with. In microseconds: nanoseconds times the
/// 1 000 000 below would overflow an i64 after two and a half hours of recording.
#[cfg(target_os = "linux")]
pub fn qpc() -> i64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid structure to fill; this clock always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec * 1_000_000 + t.tv_nsec / 1000
}
#[cfg(target_os = "linux")]
pub fn qpc_frequency() -> i64 {
    1_000_000
}

#[derive(Default, Clone, Copy)]
struct Pause {
    paused: bool,
    start: i64,
    accumulated_us: i64,
}
pub struct EngineClock {
    origin: i64,
    pause: RwLock<Pause>,
}
impl Default for EngineClock {
    fn default() -> Self {
        Self::new()
    }
}
impl EngineClock {
    pub fn new() -> Self {
        Self::from_qpc_origin(qpc())
    }
    pub fn from_qpc_origin(origin: i64) -> Self {
        Self { origin, pause: RwLock::new(Pause::default()) }
    }
    pub fn engine_now_us(&self) -> i64 {
        let p = *self.pause.read().unwrap();
        let ts = qpc();
        (ts - self.origin) * 1_000_000 / qpc_frequency()
            - p.accumulated_us
            - if p.paused { (ts - p.start) * 1_000_000 / qpc_frequency() } else { 0 }
    }
    pub fn is_paused(&self) -> bool {
        self.pause.read().unwrap().paused
    }
    pub fn set_paused(&self, paused: bool) {
        let mut p = self.pause.write().unwrap();
        if p.paused == paused {
            return;
        }
        if paused {
            p.start = qpc();
        } else {
            p.accumulated_us += (qpc() - p.start) * 1_000_000 / qpc_frequency();
        }
        p.paused = paused;
    }
}
/// Explicit session clock argument prevents accidental absolute-QPC/session-epoch mixing.
pub fn engine_now_us(clock: &EngineClock) -> i64 {
    clock.engine_now_us()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn pauses_do_not_count_and_long_sessions_do_not_overflow() {
        let clock = EngineClock::new();
        std::thread::sleep(Duration::from_millis(30));
        clock.set_paused(true);
        let at = clock.engine_now_us();
        assert!((25_000..2_000_000).contains(&at), "{at}");
        std::thread::sleep(Duration::from_millis(30));
        assert!((clock.engine_now_us() - at).abs() < 1000);
        clock.set_paused(false);
        assert!(clock.engine_now_us() >= at);
        let day = 24 * 3600;
        let old = EngineClock::from_qpc_origin(qpc() - day * qpc_frequency());
        assert!((old.engine_now_us() - day * 1_000_000).abs() < 1_000_000);
    }
}
