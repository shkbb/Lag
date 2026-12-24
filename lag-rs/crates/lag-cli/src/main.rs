//! lag-cli: Lag in the terminal. The same recorder, settings and library as the window version, without a window.
mod app;
mod clips;
mod commands;
mod config;
mod paint;
mod session;
mod term;
mod theme;
mod view;

use std::sync::{
    mpsc::{channel, Sender},
    Mutex, OnceLock,
};

/// What wakes up the main thread.
pub enum Message {
    Work(Box<dyn FnOnce() + Send>),
    Key(term::Key),
}
static MAIN: OnceLock<Mutex<Sender<Message>>> = OnceLock::new();
pub fn sender() -> Sender<Message> {
    MAIN.get().expect("set in main").lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn main() {
    let (send, messages) = channel();
    let _ = MAIN.set(Mutex::new(send));
    lag_service::set_main_thread(|work| drop(sender().send(Message::Work(work))));
    lag_service::system::prepare();
    #[cfg(target_os = "linux")]
    lag_capture::linux::portal::in_terminal();
    lag_core::i18n::set_language(config::load().language.as_deref().unwrap_or("en"));
    // FFmpeg's own messages would be written over the picture; what matters is in Lag's log
    // SAFETY: sets a number in libavutil.
    unsafe { lag_ffi::ffmpeg::av_log_set_level(-8) };

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(why) = commands::run(&args, &messages) {
        eprintln!("lag-cli: {why}");
        std::process::exit(1);
    }
    // like the window: graphics and PipeWire threads live on, and running their libraries' destructors under them
    // ends in a crash
    let _ = std::io::Write::flush(&mut std::io::stdout());
    lag_service::system::end_process();
}
