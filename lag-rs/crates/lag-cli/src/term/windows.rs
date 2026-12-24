//! `term.rs` on Windows.
use std::{
    io::Result,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};
use windows::{
    core::BOOL,
    Win32::System::Console::{
        GetConsoleMode, GetConsoleOutputCP, GetConsoleScreenBufferInfo, GetStdHandle, SetConsoleCtrlHandler,
        SetConsoleMode, SetConsoleOutputCP, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT,
        DISABLE_NEWLINE_AUTO_RETURN, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    },
};

static BEFORE: Mutex<Option<(CONSOLE_MODE, CONSOLE_MODE, u32)>> = Mutex::new(None);
static QUIT: AtomicBool = AtomicBool::new(false);

pub(super) fn raw(on: bool) -> Result<()> {
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let (input, output) = (GetStdHandle(STD_INPUT_HANDLE)?, GetStdHandle(STD_OUTPUT_HANDLE)?);
        if !on {
            if let Some((i, o, page)) = before.take() {
                let _ = SetConsoleMode(input, i);
                let _ = SetConsoleMode(output, o);
                let _ = SetConsoleOutputCP(page);
            }
            return Ok(());
        }
        let (mut i, mut o) = (CONSOLE_MODE(0), CONSOLE_MODE(0));
        GetConsoleMode(input, &mut i)?;
        GetConsoleMode(output, &mut o)?;
        *before = Some((i, o, GetConsoleOutputCP()));
        SetConsoleMode(
            output,
            ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
        )?;
        SetConsoleMode(input, ENABLE_VIRTUAL_TERMINAL_INPUT)?;
        let _ = SetConsoleOutputCP(65001);
    }
    Ok(())
}
/// Columns and rows.
pub fn size() -> (usize, usize) {
    unsafe {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        let known = GetStdHandle(STD_OUTPUT_HANDLE).and_then(|h| GetConsoleScreenBufferInfo(h, &mut info));
        if known.is_ok() {
            let w = info.srWindow;
            return ((w.Right - w.Left + 1).max(1) as usize, (w.Bottom - w.Top + 1).max(1) as usize);
        }
    }
    (80, 24)
}

unsafe extern "system" fn quit(event: u32) -> BOOL {
    QUIT.store(true, Ordering::Release);
    if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
        // the window closes: Windows ends the program as soon as this returns, the recorder needs a moment
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
    true.into()
}
/// From here on Ctrl+C and a closed window are asked for with `asked_to_quit`: Lag stops in order.
pub fn hear_quit() {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(quit), true);
    }
}
pub fn asked_to_quit() -> bool {
    QUIT.load(Ordering::Acquire)
}
