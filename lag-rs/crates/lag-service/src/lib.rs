//! Lag without its window: recording, hotkeys, screenshots, the clips on the disk, the cloud, what the system is asked
//! for. The app (lag-app) and the terminal version (lag-cli) are two faces of this one crate.
//!
//! Background threads give their results to the program's main thread through `on_main`: the app's event loop, or the
//! terminal version's own.
use std::sync::OnceLock;

pub mod clip_merge;
pub mod cloud;
pub mod ffmpeg;
pub mod hotkeys;
pub mod library;
pub mod recorder;
pub mod remote;
pub mod screenshot;
pub mod sound;
pub mod stats;
pub mod system;

type Work = Box<dyn FnOnce() + Send>;
static MAIN: OnceLock<fn(Work)> = OnceLock::new();

/// How work gets to the main thread. Once, before anything else here is used.
pub fn set_main_thread(post: fn(Work)) {
    let _ = MAIN.set(post);
}
/// Runs `work` on the main thread, later. Without a main loop (tests) it is dropped.
pub fn on_main(work: impl FnOnce() + Send + 'static) {
    if let Some(post) = MAIN.get() {
        post(Box::new(work));
    }
}
