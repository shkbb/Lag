//! Hotkeys where the desktop has no portal for them: the X server tells what is pressed (`lag_capture`'s
//! `linux/keys.rs`). Under Wayland that is only what goes to X11 programs, which most games are.
use super::*;
use lag_capture::linux::keys::Listener;

/// `config` is looked at with every key: a changed one needs no new listener.
pub(super) fn listen(ui: &Sink, config: &Arc<Mutex<Config>>) -> Result<Listener, String> {
    let (ui, config) = (ui.clone(), config.clone());
    Listener::new(move |press| {
        let (combos, talk) = {
            let config = config.lock().unwrap_or_else(|e| e.into_inner());
            (config.combos, config.ptt_enabled && config.ptt == press.code)
        };
        if talk {
            push_to_talk(&ui, press.down);
        } else if let Some(action) = combos.iter().position(|c| press.down && *c == (press.modifiers, press.code)) {
            dispatch(&ui, action);
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn x11_knows_the_keys_of_the_settings() {
        let found = |vk| (0x20..=0xffffu32).any(|symbol| lag_capture::linux::keys::virtual_key(symbol) == Some(vk));
        for (vk, name) in super::super::KEYS {
            assert!(found(vk), "{name}");
        }
    }
}
