//! Port of `Services/VfrCapture/KeystrokeTracker.cs`; native hooks replace SharpHook's feed.
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
#[path = "keystroke/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "keystroke/windows.rs"]
mod os;
pub use os::KeystrokeTracker;

pub const FADE_MS: f64 = 450.0;
fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|v| v.as_secs_f64() * 1000.0).unwrap_or(0.0)
}
#[derive(Clone)]
struct Entry {
    label: String,
    up: Option<f64>,
    /// Win32 virtual key used to verify a held key is still physically down (0 = unknown).
    vk: u32,
    down_at: f64,
}
#[derive(Default)]
struct State {
    entries: Vec<Entry>,
}
impl State {
    #[cfg(test)]
    fn push(&mut self, label: String, down: bool, at: f64) {
        self.push_vk(label, down, at, 0);
    }
    fn push_vk(&mut self, label: String, down: bool, at: f64, vk: u32) {
        let found = self.entries.iter_mut().find(|e| e.label == label);
        if down {
            if let Some(e) = found {
                if e.up.is_some() {
                    e.down_at = at;
                }
                e.up = None;
                if vk != 0 {
                    e.vk = vk;
                }
            } else {
                if self.entries.len() >= 10 {
                    self.entries.remove(0);
                }
                self.entries.push(Entry { label, up: None, vk, down_at: at });
            }
        } else if let Some(e) = found {
            e.up = Some(at);
        }
    }
    fn snapshot(&mut self, now: f64) -> Vec<(String, f32)> {
        self.entries.retain(|e| e.up.is_none_or(|up| now - up <= FADE_MS));
        self.entries
            .iter()
            .map(|e| {
                (e.label.clone(), e.up.map(|up| (1.0 - (now - up) / FADE_MS).clamp(0.0, 1.0) as f32).unwrap_or(1.0))
            })
            .collect()
    }
}
/// The label of a key or, from 0x10001, of a mouse button.
fn label(code: u32) -> Option<String> {
    if code >= 0x10000 {
        Some(mouse_label(code - 0x10000))
    } else {
        virtual_key_label(code)
    }
}
fn mouse_label(button: u32) -> String {
    match button {
        1 => "LMB".into(),
        2 => "RMB".into(),
        3 => "MMB".into(),
        _ => format!("M{button}"),
    }
}
/// SharpHook label conversion, including its permissive fallback guards.
pub fn key_label(name: &str) -> Option<String> {
    let name = name.strip_prefix("Vc")?;
    let label = match name {
        "LeftShift" | "RightShift" => "Shift",
        "LeftControl" | "RightControl" => "Ctrl",
        "LeftAlt" | "RightAlt" => "Alt",
        "LeftMeta" | "RightMeta" => "Win",
        "Space" => "Space",
        "Enter" => "Enter",
        "Backspace" => "Bksp",
        "Escape" => "Esc",
        "Tab" => "Tab",
        "CapsLock" => "Caps",
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Minus" => "-",
        "Equals" => "=",
        "OpenBracket" => "[",
        "CloseBracket" => "]",
        "Backquote" | "BackQuote" => "`",
        _ if name.len() == 1
            || (name.len() == 2 && (name.starts_with('1') || name.as_bytes()[1].is_ascii_digit()))
            || (name.starts_with('F') && name.len() <= 3) =>
        {
            name
        }
        _ => return None,
    };
    Some(label.into())
}
// SharpHook 5.3.9 exposes virtual-key labels. Extended Enter is NumPadEnter,
// which C# deliberately does not badge. Decode only on the compositor thread.
fn virtual_key_label(code: u32) -> Option<String> {
    let vk = code & 0xff;
    if vk == 0x0d && code & 0x100 != 0 {
        return None;
    }
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5a).contains(&vk) {
        return char::from_u32(vk).map(|c| c.to_string());
    }
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x6f));
    }
    let name = match vk {
        0x10 | 0xa0 | 0xa1 => "LeftShift",
        0x11 | 0xa2 | 0xa3 => "LeftControl",
        0x12 | 0xa4 | 0xa5 => "LeftAlt",
        0x5b | 0x5c => "LeftMeta",
        0x20 => "Space",
        0x0d => "Enter",
        0x08 => "Backspace",
        0x1b => "Escape",
        0x09 => "Tab",
        0x14 => "CapsLock",
        0x26 => "Up",
        0x28 => "Down",
        0x25 => "Left",
        0x27 => "Right",
        0xbc => "Comma",
        0xbe => "Period",
        0xbf => "Slash",
        0xdc => "Backslash",
        0xba => "Semicolon",
        0xde => "Quote",
        0xbd => "Minus",
        0xbb => "Equals",
        0xdb => "OpenBracket",
        0xdd => "CloseBracket",
        0xc0 => "BackQuote",
        _ => return None,
    };
    key_label(&format!("Vc{name}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fade_repress_order_and_cap() {
        let mut s = State::default();
        s.push("W".into(), true, 0.0);
        s.push("W".into(), false, 10.0);
        assert_eq!(s.snapshot(235.0), vec![("W".into(), 0.5)]);
        assert_eq!(s.snapshot(460.0), vec![("W".into(), 0.0)]);
        s.push("W".into(), true, 461.0);
        assert_eq!(s.snapshot(1000.0)[0].1, 1.0);
        s.push("W".into(), false, 1000.0);
        assert!(s.snapshot(1451.0).is_empty());
        for n in 0..11 {
            s.push(n.to_string(), true, 0.0);
        }
        assert_eq!(s.snapshot(0.0).len(), 10);
        assert_eq!(s.snapshot(0.0)[0].0, "1");
    }
    #[test]
    fn labels() {
        assert_eq!(key_label("VcRightControl").as_deref(), Some("Ctrl"));
        assert_eq!(virtual_key_label(0x57).as_deref(), Some("W"));
        assert_eq!(virtual_key_label(0x126).as_deref(), Some("↑"));
        assert!(virtual_key_label(0x68).is_none()); // NumPad8.
        assert!(virtual_key_label(0x10d).is_none()); // NumPadEnter.
        assert_eq!(virtual_key_label(0xc0).as_deref(), Some("`"));
        assert_eq!(virtual_key_label(0x87).as_deref(), Some("F24"));
        assert_eq!(key_label("VcLeft").as_deref(), Some("←"));
        assert!(key_label("VcNumPad1").is_none());
    }
}
