//! Commands from outside, to the Lag that runs already: `Lag --do save`, `lag-cli save`. A desktop without a portal
//! for hotkeys (Sway, i3, bspwm...) can bind a key to them, and so can a script or a Stream Deck.
#[cfg(windows)]
#[path = "remote/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "remote/linux.rs"]
mod os;

/// Shows the window; the terminal version has none.
pub const SHOW: &str = "show";
/// settings.json was changed by another program (`lag-cli config`): read it again.
pub const SETTINGS: &str = "settings";
/// The hotkeys' own names (`hotkeys::ACTIONS`), `show` and `settings`.
pub fn known(command: &str) -> Option<&'static str> {
    crate::hotkeys::ACTIONS.into_iter().chain([SHOW, SETTINGS]).find(|a| *a == command)
}
/// `Lag --do <command>`
pub fn asked() -> Option<&'static str> {
    let mut args = std::env::args().skip_while(|a| a != "--do");
    args.next()?;
    known(&args.next()?)
}
/// To the Lag that runs already. False: none took it.
pub fn send(command: &'static str) -> bool {
    match os::send(command) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[Remote] the running Lag did not take `{command}`: {e}");
            false
        }
    }
}
/// Listens as long as Lag runs, on a thread of its own. The single instance lock is held: nobody else does.
pub fn listen(heard: impl Fn(&'static str) + Send + 'static) {
    if let Err(e) = os::listen(heard) {
        log::warn!("[Remote] no commands from outside: {e}");
    }
}
