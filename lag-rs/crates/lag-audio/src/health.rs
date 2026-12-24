//! Process loopback health checks for WasapiAudioSource.cs.
use std::sync::atomic::{AtomicBool, Ordering};
static WARNING: AtomicBool = AtomicBool::new(false);
pub fn take_game_audio_warning() -> bool {
    WARNING.swap(false, Ordering::AcqRel)
}
pub(crate) fn warn_game() {
    WARNING.store(true, Ordering::Release);
}

/// A captured second quieter than this is silence.
pub(crate) const SILENT: f32 = 0.00001;
const FIRST_WAIT: u32 = 15;
const LONGEST_WAIT: u32 = 240;

/// Decides when a silent capture is opened again. Each try that brought no sound doubles the wait before the
/// next one (2026-12-21: 95 useless reopenings of Discord in 40 minutes).
#[derive(Default)]
pub(crate) struct Guard {
    missed: u8,
    cooldown: u32,
    wait: u32,
    pub warned: bool,
}
impl Guard {
    /// One second: the captured peak and Windows' own meter (None = no active session, which proves nothing).
    pub fn tick(&mut self, pcm: f32, windows: Option<f32>) -> bool {
        self.cooldown = self.cooldown.saturating_sub(1);
        if pcm > SILENT {
            *self = Self::default();
        } else if windows.is_some_and(|peak| peak > 0.0001) {
            self.missed = self.missed.saturating_add(1);
        } else {
            self.missed = 0;
        }
        if self.missed >= 3 && self.cooldown == 0 {
            self.wait = (self.wait * 2).clamp(FIRST_WAIT, LONGEST_WAIT);
            self.cooldown = self.wait;
            self.missed = 0;
            return true;
        }
        false
    }
    pub fn wait(&self) -> u32 {
        self.wait
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silence_requires_independent_evidence_and_useless_retries_back_off() {
        let mut g = Guard::default();
        for _ in 0..60 {
            assert!(!g.tick(0., Some(0.)));
            assert!(!g.tick(0., None));
        }
        for _ in 0..2 {
            assert!(!g.tick(0., Some(0.2)));
        }
        assert!(!g.tick(0.1, Some(0.2)));
        let at: Vec<_> = (0..1000).filter(|_| g.tick(0., Some(0.2))).collect();
        assert_eq!(at, [2, 17, 47, 107, 227, 467, 707, 947]);
        // sound came back: the next loss is acted on at once again
        assert!(!g.tick(0.1, Some(0.2)));
        assert_eq!((0..20).filter(|_| g.tick(0., Some(0.2))).collect::<Vec<_>>(), [2, 17]);
    }
}
