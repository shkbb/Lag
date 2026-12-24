//! `hotkeys.rs` on Linux: the desktop's GlobalShortcuts portal (GNOME, KDE, Hyprland). The desktop holds the keys and
//! tells Lag when one is pressed or let go; the first time it asks the user. Without the portal: the X server
//! (`hotkeys/x11.rs`), and `Lag --do save` bound in the desktop's own settings (shell/remote.rs).
use super::*;
use lag_capture::linux::{
    keys::Listener,
    portal::{self, Options, Portal, Refusal},
};
use std::{
    cell::{Cell, RefCell},
    sync::mpsc,
    time::Instant,
};
use zbus::{
    message::Message,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

#[path = "x11.rs"]
mod x11;

const PUSH_TO_TALK: &str = "talk";
/// How long the portal may stay silent before the X server is listened to meanwhile.
const PATIENCE: Duration = Duration::from_secs(10);

pub(super) struct Keys {
    /// Dropped with `Keys`: the thread ends.
    changed: mpsc::Sender<()>,
}
impl Keys {
    pub(super) fn new(ui: Sink, config: Arc<Mutex<Config>>) -> Self {
        let (changed, changes) = mpsc::channel();
        let _ = std::thread::Builder::new().name("LagHotkeys".into()).spawn(move || run(&ui, &config, &changes));
        Self { changed }
    }
    pub(super) fn rebind(&self) {
        let _ = self.changed.send(());
    }
}

fn run(ui: &Sink, config: &Arc<Mutex<Config>>, changes: &mpsc::Receiver<()>) {
    // the X server's keys, while the portal gives none
    let heard = RefCell::new(None);
    let deaf = || !heard.borrow().as_ref().is_some_and(Listener::is_alive);
    loop {
        let wanted = shortcuts(&config.lock().unwrap_or_else(|e| e.into_inner()));
        // held until the keys change
        let _bound = if wanted.is_empty() {
            None
        } else {
            let more = Cell::new(false);
            let (asked, waited) = (Instant::now(), Cell::new(false));
            let same = || {
                // the question stands open, or the portal waits for a part of the desktop that never started
                if asked.elapsed() > PATIENCE && !waited.replace(true) && deaf() {
                    heard.replace(without_portal(ui, config, "the desktop has not given the hotkeys yet"));
                }
                more.set(more.get() || changes.try_recv().is_ok());
                !more.get()
            };
            let bound = bind(ui, &wanted, &same);
            if more.get() {
                continue;
            }
            match bound {
                Ok(bound) => {
                    if bound.any_key {
                        heard.replace(None);
                    } else if deaf() {
                        heard.replace(without_portal(ui, config, "the desktop took the hotkeys but gave them no keys"));
                    }
                    Some(bound)
                }
                Err(Refusal::Refused) => {
                    log::warn!("[GlobalHotkeyService] the desktop gave Lag no hotkeys (not allowed).");
                    heard.replace(None);
                    None
                }
                Err(e) => {
                    if deaf() {
                        heard.replace(without_portal(ui, config, &e.to_string()));
                    }
                    None
                }
            }
        };
        if changes.recv().is_err() {
            return;
        }
        // several settings saved at once are one change
        while changes.recv_timeout(Duration::from_millis(300)).is_ok() {}
    }
}

fn without_portal(ui: &Sink, config: &Arc<Mutex<Config>>, why: &str) -> Option<Listener> {
    match x11::listen(ui, config) {
        Ok(listener) => {
            if std::env::var_os("WAYLAND_DISPLAY").is_none() {
                log::info!("[GlobalHotkeyService] hotkeys from the X server ({why}).");
            } else {
                log::warn!(
                    "[GlobalHotkeyService] {why}. The hotkeys work in X11 programs (most games); elsewhere a key \
                     of the desktop can run `Lag --do save` or `lag-cli save`."
                );
            }
            Some(listener)
        }
        Err(e) => {
            log::warn!("[GlobalHotkeyService] no hotkeys: {why}; {e}. A key can run `Lag --do save` or `lag-cli save` instead.");
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Shortcut {
    action: &'static str,
    trigger: String,
}
impl Shortcut {
    /// A desktop keeps the keys it once gave to a name: another key is another name.
    fn id(&self) -> String {
        format!("{}:{}", self.action, self.trigger)
    }
}
fn shortcuts(config: &Config) -> Vec<Shortcut> {
    let mut list: Vec<Shortcut> = ACTIONS
        .iter()
        .zip(config.combos)
        .filter_map(|(action, (mods, vk))| Some(Shortcut { action, trigger: trigger(mods, vk)? }))
        .collect();
    if config.ptt_enabled {
        list.extend(trigger(0, config.ptt).map(|trigger| Shortcut { action: PUSH_TO_TALK, trigger }));
    }
    list
}
/// A combination the way the desktops write it: "CTRL+ALT+F8" (the shortcuts specification of freedesktop.org).
fn trigger(mods: u32, vk: u32) -> Option<String> {
    let key = match vk {
        0x30..=0x39 => char::from_u32(vk)?.to_string(),
        0x41..=0x5a => char::from_u32(vk)?.to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        _ => KEYS.iter().find(|k| k.0 == vk)?.1.to_owned(),
    };
    let names = [(2, "CTRL"), (1, "ALT"), (4, "SHIFT"), (8, "LOGO")];
    let mut parts: Vec<&str> = names.iter().filter(|(bit, _)| mods & bit != 0).map(|(_, name)| *name).collect();
    parts.push(&key);
    Some(parts.join("+"))
}
/// The keys with a name: Windows' number (settings.json), xkbcommon's name.
const KEYS: [(u32, &str); 16] = [
    (0x20, "space"),
    (0x0d, "Return"),
    (0x1b, "Escape"),
    (9, "Tab"),
    (8, "BackSpace"),
    (0x2e, "Delete"),
    (0x2d, "Insert"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "Page_Up"),
    (0x22, "Page_Down"),
    (0x26, "Up"),
    (0x28, "Down"),
    (0x25, "Left"),
    (0x27, "Right"),
    (0x2c, "Print"),
];

struct Bound {
    portal: Portal,
    session: OwnedObjectPath,
    /// Hyprland leaves the keys to its configuration file: until the user writes them there, nothing is pressed.
    any_key: bool,
}
impl Drop for Bound {
    fn drop(&mut self) {
        self.portal.close_session(&self.session);
    }
}
fn bind(ui: &Sink, wanted: &[Shortcut], same: &dyn Fn() -> bool) -> Result<Bound, Refusal> {
    portal::wait_for_window(same);
    let ui = ui.clone();
    let shortcuts = Portal::open("org.freedesktop.portal.GlobalShortcuts", move |signal| {
        if let Some((action, pressed)) = signal.and_then(pressed) {
            if action == PUSH_TO_TALK {
                push_to_talk(&ui, pressed);
            } else if let Some(index) = ACTIONS.iter().position(|a| *a == action).filter(|_| pressed) {
                dispatch(&ui, index);
            }
        }
    })?;
    let session = shortcuts.session(same)?;
    let mut bound = Bound { portal: shortcuts, session, any_key: false };
    let list: Vec<(String, Options)> = wanted
        .iter()
        .map(|s| {
            let about = Options::from([
                ("description", Value::from(description(s.action))),
                ("preferred_trigger", Value::from(s.trigger.clone())),
            ]);
            (s.id(), about)
        })
        .collect();
    let given =
        bound.portal.request("BindShortcuts", Options::new(), same, |o| (&bound.session, list, portal::parent(), o))?;
    let given = triggers(&given);
    bound.any_key = given.iter().any(|(_, keys)| !keys.is_empty());
    let list: Vec<_> = given.iter().map(|(id, keys)| format!("{id} = {keys}")).collect();
    log::info!("[GlobalHotkeyService] the desktop holds the hotkeys: {}", list.join(", "));
    Ok(bound)
}
/// Which keys the desktop really gave (the user may have picked others).
fn triggers(given: &std::collections::HashMap<String, OwnedValue>) -> Vec<(String, String)> {
    type List = Vec<(String, std::collections::HashMap<String, OwnedValue>)>;
    let list = given.get("shortcuts").and_then(|v| v.try_clone().ok()).and_then(|v| List::try_from(v).ok());
    let about = |(id, about): (String, std::collections::HashMap<String, OwnedValue>)| {
        let keys = about.get("trigger_description").and_then(|v| v.downcast_ref::<String>().ok());
        (id, keys.unwrap_or_default())
    };
    list.unwrap_or_default().into_iter().map(about).collect()
}
fn description(action: &str) -> &'static str {
    lag_core::i18n::tr(match action {
        "save" => "Settings_Hotkey_SaveReplay",
        "screenshot" => "Settings_Hotkey_Screenshot",
        "pause" => "Settings_Hotkey_Pause",
        "record" => "Settings_Hotkey_Record",
        "strip" => "Settings_Hotkey_Strip",
        _ => "Settings_PttKey",
    })
}
/// (action, pressed) of the portal's `Activated` / `Deactivated`.
fn pressed(message: &Message) -> Option<(String, bool)> {
    let down = match message.header().member()?.as_str() {
        "Activated" => true,
        "Deactivated" => false,
        _ => return None,
    };
    type Body = (OwnedObjectPath, String, u64, std::collections::HashMap<String, OwnedValue>);
    let (_, id, ..) = message.body().deserialize::<Body>().ok()?;
    Some((id.split(':').next()?.to_owned(), down))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_are_written_like_the_desktops_write_them() {
        assert_eq!(trigger(0, virtual_key("VcF8")).as_deref(), Some("F8"));
        let mods = modifiers_to_win32("LeftCtrl, LeftAlt, LeftShift, LeftMeta");
        assert_eq!(trigger(mods, virtual_key("VcS")).as_deref(), Some("CTRL+ALT+SHIFT+LOGO+s"));
        assert_eq!(trigger(0, virtual_key("VcPageDown")).as_deref(), Some("Page_Down"));
        assert_eq!(trigger(2, virtual_key("VcUndefined")), None);
    }
    #[test]
    fn every_key_of_the_settings_has_its_name() {
        for (vk, _) in KEYS {
            assert_eq!(virtual_key(&key_name(vk)), vk);
        }
    }
    #[test]
    fn only_bound_keys_are_asked_for() {
        let mut settings = SettingsData {
            hotkey_key: Some("VcF8".into()),
            hotkey_modifiers: Some("None".into()),
            screenshot_key: Some("VcUndefined".into()),
            pause_key: Some("VcUndefined".into()),
            record_key: Some("VcUndefined".into()),
            strip_enabled: false,
            ptt_enabled: true,
            ptt_key: Some("VcV".into()),
            ..Default::default()
        };
        let ids = |s: &SettingsData| shortcuts(&Config::from_settings(s)).iter().map(Shortcut::id).collect::<Vec<_>>();
        assert_eq!(ids(&settings), ["save:F8", "talk:v"]);
        settings.ptt_enabled = false;
        assert_eq!(ids(&settings), ["save:F8"]);
    }
}
