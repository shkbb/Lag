//! The terminal itself: raw input, its size, the keys. Both systems speak the same escape sequences (Windows 10 1903
//! and later); `term/windows.rs` and `term/linux.rs` only switch the terminal over and back.
use std::io::{self, Read, Write};

#[cfg(target_os = "linux")]
#[path = "term/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "term/windows.rs"]
mod os;
pub use os::{asked_to_quit, hear_quit, size};

/// Another screen (what was in the terminal comes back), no cursor, no line wrap, news of the focus.
const ENTER: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1004h\x1b[2J";
const LEAVE: &str = "\x1b[0m\x1b[?1004l\x1b[?7h\x1b[?25h\x1b[?1049l";

/// The terminal belongs to Lag as long as this lives.
pub struct Terminal(());
impl Terminal {
    /// Fails when the input or the output is not a terminal.
    pub fn open(title: &str) -> io::Result<Self> {
        os::raw(true)?;
        let old = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            old(info);
        }));
        write(&format!("{ENTER}\x1b]0;{title}\x1b\\"))?;
        Ok(Self(()))
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        restore();
    }
}
fn restore() {
    let _ = write(LEAVE);
    let _ = os::raw(false);
}
pub fn write(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Ctrl and a letter.
    Ctrl(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    /// The terminal's window came to the front (true) or left it.
    Focus(bool),
}

/// Gives every key to `heard`, on a thread of its own, until the input ends.
pub fn listen(heard: impl Fn(Key) + Send + 'static) {
    std::thread::spawn(move || {
        let (mut input, mut kept, mut bytes) = (io::stdin().lock(), Vec::new(), [0u8; 1024]);
        while let Ok(n @ 1..) = input.read(&mut bytes) {
            kept.extend_from_slice(&bytes[..n]);
            let (keys, used) = parse(&kept);
            kept.drain(..used);
            keys.into_iter().for_each(&heard);
        }
    });
}
/// The keys in `input`, and how many of its bytes they took: the rest is a sequence that goes on in the next read.
fn parse(input: &[u8]) -> (Vec<Key>, usize) {
    let (mut keys, mut at) = (Vec::new(), 0);
    while let Some(&first) = input.get(at) {
        let rest = &input[at..];
        let mut length = 1;
        let key = match first {
            0x1b if rest.len() > 1 && matches!(rest[1], b'[' | b'O') => {
                // parameters, then one letter or `~`
                let Some(end) = rest[2..].iter().position(|b| (0x40..=0x7e).contains(b)) else { break };
                length = end + 3;
                sequence(&rest[2..length - 1], rest[length - 1])
            }
            0x1b => Some(Key::Esc),
            b'\r' | b'\n' => Some(Key::Enter),
            b'\t' => Some(Key::Tab),
            8 | 0x7f => Some(Key::Backspace),
            0 => None,
            1..=0x1a => Some(Key::Ctrl((b'a' + first - 1) as char)),
            0x1c..=0x1f => None,
            _ => {
                length = match first {
                    0..=0x7f => 1,
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => 1,
                };
                let Some(bytes) = rest.get(..length) else { break };
                std::str::from_utf8(bytes).ok().and_then(|s| s.chars().next()).map(Key::Char)
            }
        };
        keys.extend(key);
        at += length;
    }
    (keys, at)
}
fn sequence(parameters: &[u8], last: u8) -> Option<Key> {
    let number = parameters.split(|b| *b == b';').next().unwrap_or_default();
    Some(match (last, number) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) | (b'~', b"1" | b"7") => Key::Home,
        (b'F', _) | (b'~', b"4" | b"8") => Key::End,
        (b'~', b"3") => Key::Delete,
        (b'~', b"5") => Key::PageUp,
        (b'~', b"6") => Key::PageDown,
        (b'Z', _) => Key::BackTab,
        (b'I', _) => Key::Focus(true),
        (b'O', _) => Key::Focus(false),
        _ => return None,
    })
}

/// The Latin letter on the same key: a command works in the Ukrainian, Belarusian and Russian layouts too.
pub fn latin(c: char) -> char {
    const LAYOUTS: [(&str, &str); 2] =
        [("йцукенгшщзхїфівапролджєячсмитьбю.", "qwertyuiop[]asdfghjkl;'zxcvbnm,./"), ("ыўэъёґ", "so']`u")];
    let lower = c.to_lowercase().next().unwrap_or(c);
    LAYOUTS
        .iter()
        .find_map(|(local, us)| us.chars().nth(local.chars().position(|l| l == lower && !l.is_ascii())?))
        .unwrap_or(lower)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_and_sequences() {
        let keys = |b: &[u8]| parse(b).0;
        assert_eq!(keys("sі\r\t".as_bytes()), [Key::Char('s'), Key::Char('і'), Key::Enter, Key::Tab]);
        assert_eq!(
            keys(b"\x1b[A\x1bOB\x1b[5~\x1b[1;5C\x1b[I"),
            [Key::Up, Key::Down, Key::PageUp, Key::Right, Key::Focus(true)]
        );
        assert_eq!(keys(b"\x03\x7f\x1b"), [Key::Ctrl('c'), Key::Backspace, Key::Esc]);
        // cut in the middle: the rest waits
        assert_eq!(parse(b"a\x1b[1;"), (vec![Key::Char('a')], 1));
        assert_eq!(parse(&"і".as_bytes()[..1]), (vec![], 0));
    }
    #[test]
    fn commands_in_other_layouts() {
        assert_eq!(['і', 'з', 'Й', 'ь', 'с', 'к'].map(latin), ['s', 'p', 'q', 'm', 'c', 'r']);
        assert_eq!(['s', 'R', '1', '/', 'ы'].map(latin), ['s', 'r', '1', '/', 's']);
    }
}
