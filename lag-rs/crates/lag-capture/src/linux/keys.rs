//! What is pressed, as the X server tells it (XInput 2): the keys keep going to the program in front, and one that
//! holds the keyboard for itself, as games do, hides nothing. Under Wayland the X server hears only what goes to X11
//! programs, which most games are. Keys have Windows' numbers, as in settings.json.
use std::{
    collections::{HashMap, HashSet},
    io::{PipeWriter, Read},
    os::fd::{AsFd, AsRawFd},
    thread::JoinHandle,
};
use x11rb::{
    connection::Connection,
    protocol::{
        xinput::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, KeyButMask, Window},
        Event,
    },
    rust_connection::RustConnection,
};

type Failure = Box<dyn std::error::Error>;

pub struct Press {
    /// A key; from 0x10001 the left, right, middle and the other mouse buttons.
    pub code: u32,
    pub down: bool,
    /// What is held at a press: 1 Alt, 2 Ctrl, 4 Shift, 8 Super.
    pub modifiers: u32,
}
/// Listens until it is dropped.
pub struct Listener {
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}
impl Listener {
    /// `on_press` runs on the listener's own thread.
    pub fn new(mut on_press: impl FnMut(Press) + Send + 'static) -> Result<Self, String> {
        let failed = |e: Failure| format!("the X server: {e}");
        let (x, root) = connect().map_err(failed)?;
        let mut keys = keys(&x).map_err(failed)?;
        let (stopped, stop) = std::io::pipe().map_err(|e| e.to_string())?;
        let run = move || {
            if let Err(e) = listen(&x, root, &mut keys, stopped, &mut on_press) {
                log::info!("[keys] the X server is gone: {e}");
            }
        };
        let thread = std::thread::Builder::new().name("LagKeys".into()).spawn(run).map_err(|e| e.to_string())?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
    /// False once the X server is gone.
    pub fn is_alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn connect() -> Result<(RustConnection, Window), Failure> {
    let (x, screen) = x11rb::connect(None)?;
    let root = x.setup().roots.get(screen).ok_or("no screen")?.root;
    x.xinput_xi_query_version(2, 2)?.reply()?;
    type Mask = xinput::XIEventMask;
    let mask = Mask::RAW_KEY_PRESS | Mask::RAW_KEY_RELEASE | Mask::RAW_BUTTON_PRESS | Mask::RAW_BUTTON_RELEASE;
    let all = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] };
    x.xinput_xi_select_events(root, &[all])?.check()?;
    Ok((x, root))
}
fn listen(
    x: &RustConnection,
    root: Window,
    keys: &mut HashMap<u32, u32>,
    stopped: impl AsFd + Read,
    on_press: &mut dyn FnMut(Press),
) -> Result<(), Failure> {
    let mut held = HashSet::new();
    loop {
        while let Some(event) = x.poll_for_event()? {
            let (code, down) = match event {
                Event::XinputRawKeyPress(e) => (keys.get(&e.detail), true),
                Event::XinputRawKeyRelease(e) => (keys.get(&e.detail), false),
                Event::XinputRawButtonPress(e) => (button(e.detail), true),
                Event::XinputRawButtonRelease(e) => (button(e.detail), false),
                // another keyboard layout
                Event::MappingNotify(_) => {
                    *keys = self::keys(x)?;
                    continue;
                }
                _ => continue,
            };
            let Some(&code) = code else { continue };
            // a key that stays down is told again and again
            if if down { held.insert(code) } else { held.remove(&code) } {
                let modifiers = if down { modifiers(x.query_pointer(root)?.reply()?.mask) } else { 0 };
                on_press(Press { code, down, modifiers });
            }
        }
        let wait = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut both = [wait(x.stream().as_raw_fd()), wait(stopped.as_fd().as_raw_fd())];
        // SAFETY: two valid entries whose files live longer than the call.
        unsafe { libc::poll(both.as_mut_ptr(), 2, -1) };
        if both[1].revents != 0 {
            return Ok(());
        }
    }
}
/// X counts left, middle, right, then four for the wheel.
fn button(number: u32) -> Option<&'static u32> {
    match number {
        1 => Some(&0x10001),
        2 => Some(&0x10003),
        3 => Some(&0x10002),
        8 => Some(&0x10004),
        9 => Some(&0x10005),
        _ => None,
    }
}
fn modifiers(held: KeyButMask) -> u32 {
    let bits = [(KeyButMask::MOD1, 1), (KeyButMask::CONTROL, 2), (KeyButMask::SHIFT, 4), (KeyButMask::MOD4, 8)];
    bits.iter().filter(|(mask, _)| held.contains(*mask)).map(|(_, bit)| bit).sum()
}
/// The keyboard: X's number of a key and Windows' one.
fn keys(x: &RustConnection) -> Result<HashMap<u32, u32>, Failure> {
    let (first, last) = (x.setup().min_keycode, x.setup().max_keycode);
    let map = x.get_keyboard_mapping(first, last - first + 1)?.reply()?;
    let each = usize::from(map.keysyms_per_keycode).max(1);
    // every layout of the keyboard: the Latin letters may stand in the second one
    let of = |(i, symbols): (usize, &[u32])| {
        Some((u32::from(first) + i as u32, symbols.iter().find_map(|s| virtual_key(*s))?))
    };
    Ok(map.keysyms.chunks(each).enumerate().filter_map(of).collect())
}
/// Windows' number of a key that X calls so (keysymdef.h).
pub fn virtual_key(symbol: u32) -> Option<u32> {
    const NAMED: [(u32, u32); 37] = [
        (0x20, 0x20),   // Space
        (0xff0d, 0x0d), // Enter
        (0xff1b, 0x1b), // Escape
        (0xff09, 9),    // Tab
        (0xff08, 8),    // Backspace
        (0xffff, 0x2e), // Delete
        (0xff63, 0x2d), // Insert
        (0xff50, 0x24), // Home
        (0xff57, 0x23), // End
        (0xff55, 0x21), // Page Up
        (0xff56, 0x22), // Page Down
        (0xff52, 0x26), // Up
        (0xff54, 0x28), // Down
        (0xff51, 0x25), // Left
        (0xff53, 0x27), // Right
        (0xff61, 0x2c), // Print Screen
        (0xffe1, 0xa0), // Shift
        (0xffe2, 0xa1),
        (0xffe3, 0xa2), // Ctrl
        (0xffe4, 0xa3),
        (0xffe9, 0xa4), // Alt
        (0xffea, 0xa5),
        (0xfe03, 0xa5), // AltGr
        (0xffeb, 0x5b), // Super
        (0xffec, 0x5c),
        (0xffe5, 0x14), // Caps Lock
        (0x2c, 0xbc),   // ,
        (0x2e, 0xbe),   // .
        (0x2f, 0xbf),   // /
        (0x5c, 0xdc),   // \
        (0x3b, 0xba),   // ;
        (0x27, 0xde),   // '
        (0x2d, 0xbd),   // -
        (0x3d, 0xbb),   // =
        (0x5b, 0xdb),   // [
        (0x5d, 0xdd),   // ]
        (0x60, 0xc0),   // `
    ];
    match symbol {
        // the letters and digits stand for themselves
        0x30..=0x39 | 0x41..=0x5a => Some(symbol),
        0x61..=0x7a => Some(symbol - 0x20),
        // F1 to F24
        0xffbe..=0xffd5 => Some(symbol - 0xffbe + 0x70),
        _ => NAMED.iter().find(|s| s.0 == symbol).map(|s| s.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_keys_have_windows_numbers() {
        assert_eq!(virtual_key(0xffc5), Some(0x77), "F8");
        assert_eq!(virtual_key(0x73), Some('S' as u32));
        assert_eq!(virtual_key(0xff56), Some(0x22), "Page Down");
        assert_eq!(virtual_key(0x6f3), None, "a Cyrillic letter");
        assert_eq!(modifiers(KeyButMask::MOD1 | KeyButMask::LOCK | KeyButMask::MOD2), 1);
        assert_eq!((button(3), button(4)), (Some(&0x10002), None));
    }
}
