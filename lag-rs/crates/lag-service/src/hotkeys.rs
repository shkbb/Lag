//! Port of `Services/GlobalHotkeyService.cs` and `GlobalHotkeyManager.cs`.
//! Native callbacks only enqueue; the sink and capture results run on the main thread.
use lag_core::settings::SettingsData;
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
#[path = "hotkeys/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "hotkeys/linux.rs"]
mod os;
#[cfg(windows)]
pub use os::probe_hook;

static CAPTURING: AtomicBool = AtomicBool::new(false);
static CAPTURE_PENDING: AtomicBool = AtomicBool::new(false);
static CAPTURE_GENERATION: AtomicU64 = AtomicU64::new(0);
static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
type CaptureCallback = Box<dyn FnOnce(CapturedHotkey)>;
thread_local! {
    static CAPTURE: RefCell<Option<CaptureCallback>> = const { RefCell::new(None) };
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedHotkey {
    pub key: String,
    /// SharpHook-compatible names, persisted verbatim in settings.json.
    pub modifiers: String,
    pub cleared: bool,
}
pub fn start_capture(callback: impl FnOnce(CapturedHotkey) + 'static) {
    CAPTURE_GENERATION.fetch_add(1, Ordering::AcqRel);
    CAPTURE_PENDING.store(false, Ordering::Release);
    CAPTURE.with(|c| *c.borrow_mut() = Some(Box::new(callback)));
    CAPTURING.store(true, Ordering::Release);
}
pub fn cancel() {
    CAPTURE_GENERATION.fetch_add(1, Ordering::AcqRel);
    CAPTURE_PENDING.store(false, Ordering::Release);
    CAPTURE.with(|c| {
        c.borrow_mut().take();
    });
    CAPTURING.store(false, Ordering::Release);
    *UNTIL.lock().unwrap() = Some(Instant::now() + Duration::from_millis(800));
}
pub fn are_suppressed() -> bool {
    CAPTURING.load(Ordering::Acquire) || UNTIL.lock().unwrap().is_some_and(|t| Instant::now() < t)
}

/// C# VirtualKeyFromKeyCode's complete registration table (0 = unbound/unmapped).
/// Names and numbers are Windows' on both systems: settings.json means the same everywhere.
pub fn virtual_key(key: &str) -> u32 {
    let name = key.strip_prefix("Vc").unwrap_or(key);
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return name.as_bytes()[0].to_ascii_uppercase() as u32;
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return 0x70 + n - 1;
        }
    }
    match name {
        "Space" => 0x20,
        "Enter" => 0x0d,
        "Escape" => 0x1b,
        "Tab" => 9,
        "Backspace" => 8,
        "Delete" => 0x2e,
        "Insert" => 0x2d,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        "PrintScreen" => 0x2c,
        _ => 0,
    }
}
fn modifier_mask(text: &str) -> u32 {
    if let Ok(n) = text.parse() {
        return n;
    }
    text.split([',', '|', ' ']).fold(0, |m, name| {
        m | match name {
            "LeftShift" => 1,
            "LeftCtrl" => 2,
            "LeftMeta" => 4,
            "LeftAlt" => 8,
            "RightShift" => 16,
            "RightCtrl" => 32,
            "RightMeta" => 64,
            "RightAlt" => 128,
            "Shift" => 17,
            "Ctrl" => 34,
            "Meta" => 68,
            "Alt" => 136,
            _ => 0,
        }
    })
}
pub fn modifiers_to_win32(text: &str) -> u32 {
    mask_to_win32(modifier_mask(text))
}
fn mask_to_win32(m: u32) -> u32 {
    u32::from(m & 136 != 0)
        | (u32::from(m & 34 != 0) << 1)
        | (u32::from(m & 17 != 0) << 2)
        | (u32::from(m & 68 != 0) << 3)
}
fn modifier_name(mask: u32) -> String {
    let names = [
        (1, "LeftShift"),
        (2, "LeftCtrl"),
        (4, "LeftMeta"),
        (8, "LeftAlt"),
        (16, "RightShift"),
        (32, "RightCtrl"),
        (64, "RightMeta"),
        (128, "RightAlt"),
    ];
    let names: Vec<_> = names.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, n)| *n).collect();
    if names.is_empty() {
        "None".into()
    } else {
        names.join(", ")
    }
}
fn key_name(vk: u32) -> String {
    for name in [
        "Space",
        "Enter",
        "Escape",
        "Tab",
        "Backspace",
        "Delete",
        "Insert",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Up",
        "Down",
        "Left",
        "Right",
        "PrintScreen",
    ] {
        if virtual_key(name) == vk {
            return format!("Vc{name}");
        }
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5a => format!("Vc{}", char::from_u32(vk).unwrap()),
        0x70..=0x87 => format!("VcF{}", vk - 0x70 + 1),
        _ => "VcUndefined".into(),
    }
}
pub fn modifier_bit(vk: u32) -> u32 {
    match vk {
        0xa0 => 1,
        0xa1 => 16,
        0xa2 => 2,
        0xa3 => 32,
        0xa4 => 8,
        0xa5 => 128,
        0x5b => 4,
        0x5c => 64,
        _ => 0,
    }
}
/// What the registered hotkeys do, in the order of `Config::combos` and `dispatch`.
pub const ACTIONS: [&str; 5] = ["save", "screenshot", "pause", "record", "strip"];
#[derive(Clone, PartialEq, Eq)]
struct Config {
    combos: [(u32, u32); ACTIONS.len()],
    required: u32,
    ptt: u32,
    ptt_enabled: bool,
}
impl Config {
    fn from_settings(s: &SettingsData) -> Self {
        let combo = |m: &Option<String>, k: &Option<String>| {
            (modifiers_to_win32(m.as_deref().unwrap_or("None")), virtual_key(k.as_deref().unwrap_or("VcUndefined")))
        };
        Self {
            combos: [
                combo(&s.hotkey_modifiers, &s.hotkey_key),
                combo(&s.screenshot_modifiers, &s.screenshot_key),
                combo(&s.pause_modifiers, &s.pause_key),
                combo(&s.record_modifiers, &s.record_key),
                // off: the keys stay free for the games
                if s.strip_enabled { combo(&s.strip_modifiers, &s.strip_key) } else { (0, 0) },
            ],
            required: modifier_mask(s.hotkey_modifiers.as_deref().unwrap_or("None")),
            ptt: virtual_key(s.ptt_key.as_deref().unwrap_or("VcUndefined")),
            ptt_enabled: s.ptt_enabled,
        }
    }
}
/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// The number in `ACTIONS`.
    Action(usize),
    /// Push-to-talk held (true) or let go.
    Talk(bool),
}
/// Hears the keys, on the main thread.
pub type Sink = Arc<dyn Fn(Press) + Send + Sync>;

pub fn dispatch(sink: &Sink, action: usize) {
    let sink = sink.clone();
    crate::on_main(move || {
        if are_suppressed() {
            return;
        }
        log::info!("[GlobalHotkeyService] {} hotkey pressed.", ACTIONS.get(action).unwrap_or(&"?"));
        sink(Press::Action(action));
    });
}
/// A key pressed while a new hotkey is being chosen. True = it was taken.
pub fn capture_key(vk: u32, mods: u32) -> bool {
    if !CAPTURING.load(Ordering::Acquire) || modifier_bit(vk) != 0 || CAPTURE_PENDING.swap(true, Ordering::AcqRel) {
        return false;
    }
    let generation = CAPTURE_GENERATION.load(Ordering::Acquire);
    let captured = CapturedHotkey { key: key_name(vk), modifiers: modifier_name(mods), cleared: vk == 0x1b };
    crate::on_main(move || {
        if CAPTURE_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        let cb = CAPTURE.with(|c| c.borrow_mut().take());
        if let Some(cb) = cb {
            cancel();
            cb(captured);
        }
    });
    true
}
/// Push-to-talk held or let go (letting go always counts).
fn push_to_talk(sink: &Sink, held: bool) {
    let sink = sink.clone();
    crate::on_main(move || {
        if !held || !are_suppressed() {
            sink(Press::Talk(held));
        }
    });
}

/// The keys as long as this lives: hotkeys reach Lag whatever program is in front.
pub struct Hotkeys {
    keys: os::Keys,
    config: Arc<Mutex<Config>>,
    sink: Sink,
}
impl Hotkeys {
    pub fn new(settings: &SettingsData, sink: Sink) -> Self {
        let config = Arc::new(Mutex::new(Config::from_settings(settings)));
        let keys = os::Keys::new(sink.clone(), config.clone());
        Self { keys, config, sink }
    }
    /// The settings changed.
    pub fn update(&self, settings: &SettingsData) {
        let next = Config::from_settings(settings);
        let mut old = self.config.lock().unwrap();
        if *old == next {
            return;
        }
        let let_go = old.ptt_enabled && (!next.ptt_enabled || next.ptt != old.ptt);
        *old = next;
        drop(old);
        if let_go {
            (self.sink)(Press::Talk(false));
        }
        self.keys.rebind();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk_mapping() {
        for c in b'A'..=b'Z' {
            assert_eq!(virtual_key(&format!("Vc{}", c as char)), c as u32);
        }
        for c in b'0'..=b'9' {
            assert_eq!(virtual_key(&format!("Vc{}", c as char)), c as u32);
        }
        for n in 1..=24 {
            assert_eq!(virtual_key(&format!("VcF{n}")), 0x6f + n);
        }
        for n in ["VcUndefined", "VcF0", "VcF25", "VcLeftShift", ""] {
            assert_eq!(virtual_key(n), 0);
        }
        for vk in [8, 9, 13, 27, 32, 33, 34, 35, 36, 37, 38, 39, 40, 44, 45, 46] {
            assert_eq!(virtual_key(&key_name(vk)), vk);
        }
    }
    #[test]
    fn modifier_mapping() {
        assert_eq!(modifiers_to_win32("LeftAlt"), 1);
        assert_eq!(modifiers_to_win32("RightCtrl, LeftShift"), 6);
        assert_eq!(modifiers_to_win32("LeftMeta | RightAlt | LeftCtrl | RightShift"), 15);
        assert_eq!(modifiers_to_win32("None"), 0);
        assert_eq!(modifiers_to_win32("255"), 15);
        for mask in 0..256 {
            assert_eq!(modifier_mask(&modifier_name(mask)), mask);
        }
    }
    #[test]
    fn unbound_stays_unbound() {
        let s = SettingsData { hotkey_key: Some("VcUndefined".into()), ..Default::default() };
        assert_eq!(Config::from_settings(&s).combos[0].1, 0);
        // the strip takes no keys until it is switched on; then Alt+F6 unless changed
        assert_eq!(Config::from_settings(&s).combos[4], (0, 0));
        let s = SettingsData { strip_enabled: true, ..Default::default() };
        assert_eq!(Config::from_settings(&s).combos[4], (1, 0x75));
    }
}
