//! `term.rs` on Linux.
use std::{
    io::{Error, Result},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

static BEFORE: Mutex<Option<libc::termios>> = Mutex::new(None);
static QUIT: AtomicBool = AtomicBool::new(false);

pub(super) fn raw(on: bool) -> Result<()> {
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if !on {
            if let Some(mode) = before.take() {
                libc::tcsetattr(0, libc::TCSAFLUSH, &mode);
            }
            return Ok(());
        }
        let mut mode = std::mem::zeroed();
        if libc::isatty(1) != 1 || libc::tcgetattr(0, &mut mode) != 0 {
            return Err(Error::last_os_error());
        }
        *before = Some(mode);
        libc::cfmakeraw(&mut mode);
        if libc::tcsetattr(0, libc::TCSAFLUSH, &mode) != 0 {
            return Err(Error::last_os_error());
        }
        // what libraries write about themselves would land in the middle of the picture
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if null >= 0 {
            libc::dup2(null, 2);
            libc::close(null);
        }
    }
    Ok(())
}
/// Columns and rows.
pub fn size() -> (usize, usize) {
    unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut size) == 0 && size.ws_col > 0 {
            return (size.ws_col as usize, size.ws_row as usize);
        }
    }
    (80, 24)
}

extern "C" fn quit(_: libc::c_int) {
    QUIT.store(true, Ordering::Release);
}
/// From here on Ctrl+C, a closed terminal and `kill` are asked for with `asked_to_quit`: Lag stops in order.
pub fn hear_quit() {
    let handler = quit as extern "C" fn(libc::c_int);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        unsafe { libc::signal(signal, handler as libc::sighandler_t) };
    }
}
pub fn asked_to_quit() -> bool {
    QUIT.load(Ordering::Acquire)
}
