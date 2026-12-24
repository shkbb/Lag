//! A new hotkey is chosen while Lag has the keyboard: under Wayland only its own window hears the keys.
use super::{capture_key, modifier_bit, virtual_key};
use slint::winit_030::winit::{
    event::{ElementState, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
};
use std::cell::Cell;

/// winit's keys with a name, and that name in the settings.
const KEYS: [(KeyCode, &str); 16] = [
    (KeyCode::Space, "Space"),
    (KeyCode::Enter, "Enter"),
    (KeyCode::Escape, "Escape"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Backspace, "Backspace"),
    (KeyCode::Delete, "Delete"),
    (KeyCode::Insert, "Insert"),
    (KeyCode::Home, "Home"),
    (KeyCode::End, "End"),
    (KeyCode::PageUp, "PageUp"),
    (KeyCode::PageDown, "PageDown"),
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
    (KeyCode::PrintScreen, "PrintScreen"),
];

fn number(code: KeyCode) -> Option<u32> {
    if let Some(key) = KEYS.iter().find(|k| k.0 == code) {
        return Some(virtual_key(key.1));
    }
    let name = format!("{code:?}");
    let one = |prefix: &str| name.strip_prefix(prefix).filter(|n| n.len() == 1).map(|n| n.as_bytes()[0] as u32);
    let function = || name.strip_prefix('F')?.parse::<u32>().ok().filter(|n| (1..=24).contains(n));
    one("Key").or_else(|| one("Digit")).or_else(|| Some(0x70 + function()? - 1))
}
fn modifier(code: KeyCode) -> u32 {
    match code {
        KeyCode::ShiftLeft => 0xa0,
        KeyCode::ShiftRight => 0xa1,
        KeyCode::ControlLeft => 0xa2,
        KeyCode::ControlRight => 0xa3,
        KeyCode::AltLeft => 0xa4,
        KeyCode::AltRight => 0xa5,
        KeyCode::SuperLeft => 0x5b,
        KeyCode::SuperRight => 0x5c,
        _ => 0,
    }
}
/// The main window's events: a new hotkey is chosen while Lag has the keyboard. True: the key was taken.
pub fn window_key(event: &WindowEvent) -> bool {
    thread_local! { static HELD: Cell<u32> = const { Cell::new(0) }; }
    let WindowEvent::KeyboardInput { event, .. } = event else {
        if matches!(event, WindowEvent::Focused(false)) {
            HELD.set(0);
        }
        return false;
    };
    let PhysicalKey::Code(code) = event.physical_key else { return false };
    let (bit, down) = (modifier_bit(modifier(code)), event.state == ElementState::Pressed);
    HELD.set(if down { HELD.get() | bit } else { HELD.get() & !bit });
    down && !event.repeat && number(code).is_some_and(|vk| capture_key(vk, HELD.get()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_key_of_the_settings_can_be_pressed() {
        for (code, name) in KEYS {
            assert_ne!(virtual_key(name), 0, "{name}");
            assert_eq!(number(code), Some(virtual_key(name)));
        }
        assert_eq!(number(KeyCode::KeyG), Some('G' as u32));
        assert_eq!(number(KeyCode::Digit7), Some('7' as u32));
        assert_eq!(number(KeyCode::F13), Some(virtual_key("VcF13")));
        assert_eq!(number(KeyCode::Fn), None);
        assert_eq!(number(KeyCode::ShiftLeft), None);
    }
}
