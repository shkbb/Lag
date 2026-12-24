//! `keystroke.rs` on Linux: the X server tells what is pressed (`linux/keys.rs`). A game that is a Wayland program
//! itself keeps its keys: no desktop tells them to others.
use super::{label, now_ms, State};
use crate::linux::keys::{Listener, Press};
use std::sync::mpsc;

pub struct KeystrokeTracker {
    pressed: mpsc::Receiver<(Press, f64)>,
    state: State,
    _listener: Listener,
}
impl KeystrokeTracker {
    pub fn new() -> Result<Self, String> {
        let (send, pressed) = mpsc::channel();
        let listener = Listener::new(move |press| {
            let _ = send.send((press, now_ms()));
        })?;
        Ok(Self { pressed, state: State::default(), _listener: listener })
    }
    pub fn snapshot(&mut self) -> Vec<(String, f32)> {
        for (press, at) in self.pressed.try_iter() {
            if let Some(label) = label(press.code) {
                self.state.push_vk(label, press.down, at, 0);
            }
        }
        self.state.snapshot(now_ms())
    }
}
