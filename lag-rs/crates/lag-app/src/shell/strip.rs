//! The strip of tiles over the game (owner, 2026-12-22: "like the old Xbox Game Bar, not so bulky"): start / stop
//! recording, save a replay, take a screenshot, switch the microphone off, choose the microphone and the output that
//! are recorded, open Lag - without leaving the game. Off until it is switched on in Settings > Overlay.
//!
//! One window for the whole run, made hidden at start-up like the notification's. Open, it covers the screen of the
//! game: everything but the strip darkens, a click there closes it. Unlike it, the strip TAKES the
//! keyboard and mouse while it is open (nothing could be clicked otherwise: a game holds the mouse) and gives them
//! back to the window that had them when it closes. Nothing is put inside the game; above an exclusive full-screen
//! game no other window can be shown, so there the strip does not open. Closed, it draws nothing.
use super::{hud, nofocus};
use crate::{
    app_ctx::AppCtx,
    views::{main_vm, settings},
    AppWindow, ComponentHandle, GameStripWindow, MainVM,
};
use lag_core::{i18n, settings::SettingsData};
use slint::{Timer, TimerMode};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the replay tile says "Saved".
const SAVED: Duration = Duration::from_millis(1500);
/// The transparent last frame is drawn before the window is hidden: the next opening must not flash the old one.
const SETTLE: Duration = Duration::from_millis(60);
/// After closing, before the action: the strip must be off the screenshot, and the game back in front when Lag
/// looks for the game to record.
const AFTER_CLOSE: Duration = Duration::from_millis(250);
const RECORD: i32 = 0;
const SAVE: i32 = 1;
const SCREENSHOT: i32 = 2;
const MIC: i32 = 3;
// 4 and 5 open the lists of devices (ui/game_strip.slint)
const OPEN_LAG: i32 = 6;

struct Strip {
    window: GameStripWindow,
    ui: crate::Weak<AppWindow>,
    ctx: std::rc::Weak<AppCtx>,
    /// the native window exists and may take the keyboard
    ready: bool,
    open: bool,
    /// the window that had the keyboard before the strip
    before: isize,
    saved_until: Option<Instant>,
    lists: Lists,
    ticker: Rc<Timer>,
    settle: Rc<Timer>,
}
thread_local! { static STRIP: RefCell<Option<Strip>> = const { RefCell::new(None) }; }

fn with<R>(f: impl FnOnce(&mut Strip) -> R) -> Option<R> {
    STRIP.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// What the tiles say.
#[derive(Debug, Clone, Default, PartialEq)]
struct View {
    record: String,
    target: String,
    save: String,
    save_filled: bool,
    save_enabled: bool,
    mic: String,
}
#[derive(Debug, Clone, Default)]
struct Now {
    recording: bool,
    starting: bool,
    paused: bool,
    saving: bool,
    just_saved: bool,
    /// "1:05 / 2:00": how much of the replay is there already
    buffer: String,
    target: Option<String>,
    mic_off: bool,
    /// the sound of the game itself (and of chosen apps) is recorded: which output plays it does not matter
    own_sound: bool,
}
fn tr(key: &str) -> String {
    i18n::tr(key).into()
}
fn save_text(length: &str) -> String {
    i18n::format("Strip_Save", &[length]).unwrap_or_default()
}
fn view(now: &Now) -> View {
    let length = now.buffer.split(" / ").next().unwrap_or_default();
    View {
        record: tr(if now.starting {
            "Status_Starting"
        } else if now.recording {
            "Strip_Stop"
        } else {
            "Strip_Record"
        }),
        target: if !now.recording {
            tr("Strip_Idle")
        } else if now.paused {
            tr("Status_Paused")
        } else {
            now.target.clone().unwrap_or_else(|| tr("Status_Recording"))
        },
        save: if !now.recording {
            tr("Strip_Nothing")
        } else if now.saving {
            tr("Strip_Saving")
        } else if now.just_saved {
            tr("Strip_Saved")
        } else {
            save_text(length)
        },
        save_filled: now.recording,
        save_enabled: now.recording && !now.saving && !now.just_saved,
        mic: tr(if now.mic_off { "Strip_MicOff" } else { "Settings_Microphone" }),
    }
}
/// Every text the replay tile can show, one per line (ui/game_strip.slint keeps the width of the longest).
fn save_room() -> String {
    [save_text("88:88"), tr("Strip_Nothing"), tr("Strip_Saving"), tr("Strip_Saved")].join("\n")
}
fn apply(window: &GameStripWindow, now: &Now, mic_available: bool) {
    let v = view(now);
    window.set_recording(now.recording);
    window.set_starting(now.starting);
    window.set_record_label(v.record.into());
    window.set_target_label(v.target.into());
    window.set_save_label(v.save.into());
    window.set_save_room(save_room().into());
    window.set_save_filled(v.save_filled);
    window.set_save_enabled(v.save_enabled);
    window.set_shot_label(i18n::tr("Settings_Hotkey_Screenshot").into());
    window.set_mic_on(!now.mic_off && mic_available);
    window.set_mic_available(mic_available);
    window.set_mic_label(v.mic.into());
    window.set_mic_room([tr("Strip_MicOff"), tr("Settings_Microphone")].join("\n").into());
    window.set_mic_heading(i18n::tr("Settings_Microphone").into());
    window.set_output_label(i18n::tr("Strip_Headphones").into());
    window.set_output_heading(i18n::tr("Strip_OutputTitle").into());
    window.set_output_note(if now.own_sound { tr("Strip_OutputNote") } else { String::new() }.into());
}
/// The strip with made-up contents, for the headless UI check.
pub fn demo(state: &str, theme: &str) -> Option<GameStripWindow> {
    let window = nofocus::make::<GameStripWindow>().ok()?;
    window.set_theme_mode(theme.into());
    let idle = Now { buffer: "0:00".into(), ..Now::default() };
    let recording =
        Now { recording: true, buffer: "2:00 / 2:00".into(), target: Some("Counter-Strike 2".into()), ..idle.clone() };
    let now = match state {
        "idle" => idle,
        "starting" => Now { starting: true, ..idle },
        "saving" => Now { saving: true, ..recording },
        "saved" => Now { just_saved: true, ..recording },
        "muted" => Now { mic_off: true, ..recording },
        "outputs-game" => Now { own_sound: true, ..recording },
        _ => recording,
    };
    let names = |n: &[&str]| model(n.iter().map(|s| (*s).into()).collect());
    window.set_mics(names(&[
        &tr("Option_DefaultDevice"),
        "Microphone (USB Audio)",
        "Headset Microphone (Wireless Headset)",
    ]));
    window.set_mic_chosen(1);
    window.set_outputs(names(&[
        &tr("Option_DefaultDevice"),
        "Headphones (Wireless Gaming Headset with a very long name)",
        "Speakers (Realtek(R) Audio)",
        "HDMI (NVIDIA High Definition Audio)",
    ]));
    window.set_menu(match state {
        "mics" => 1,
        "outputs" | "outputs-game" => 2,
        _ => 0,
    });
    apply(&window, &now, true);
    window.set_shown(true);
    window.show().ok()?;
    Some(window)
}

/// Makes the strip when it is switched on; it follows the switch in Settings from then on.
pub fn init(ui: &AppWindow, ctx: &Rc<AppCtx>) {
    if ctx.settings().strip_enabled {
        build(ui, ctx);
    }
    let (ui, weak) = (ui.as_weak(), Rc::downgrade(ctx));
    ctx.on_settings_changed(move |s| {
        let made = with(|strip| {
            strip.window.set_theme_mode(s.theme.as_deref().unwrap_or("dark").into());
        })
        .is_some();
        match (s.strip_enabled, made) {
            (true, false) => {
                if let (Some(ui), Some(ctx)) = (ui.upgrade(), weak.upgrade()) {
                    build(&ui, &ctx);
                }
            }
            (false, true) => shutdown(),
            _ => {}
        }
    });
}
fn build(ui: &AppWindow, ctx: &Rc<AppCtx>) {
    let window = match nofocus::make::<GameStripWindow>() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("[Strip] no window: {e}");
            return;
        }
    };
    window.set_theme_mode(ctx.settings().theme.as_deref().unwrap_or("dark").into());
    window.on_activate(activate);
    window.on_close(|| close(true));
    // Alt+F4 closes the strip, not its window: that one lives as long as Lag
    window.window().on_close_requested(|| {
        close(true);
        slint::CloseRequestResponse::KeepWindowShown
    });
    window.on_choose(choose);
    window.on_placed(placed);
    {
        use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
        window.window().on_winit_window_event(move |_, event| {
            if matches!(event, winit::event::WindowEvent::Focused(false)) {
                // looked at after this event, when Windows has settled who is in front
                Timer::single_shot(Duration::ZERO, lost_focus);
            }
            EventResult::Propagate
        });
    }
    STRIP.with(|slot| {
        *slot.borrow_mut() = Some(Strip {
            window,
            ui: ui.as_weak(),
            ctx: Rc::downgrade(ctx),
            ready: false,
            open: false,
            before: 0,
            saved_until: None,
            lists: Lists::default(),
            ticker: Rc::default(),
            settle: Rc::default(),
        })
    });
    // like the notification's window: made once the event loop runs
    Timer::single_shot(Duration::ZERO, create);
}
/// Makes the native window under the non-activating guard, so nothing loses the keyboard at start-up.
fn create() {
    let Some(window) = with(|s| s.window.clone_strong()) else { return };
    nofocus::apply_no_focus(window.window(), false, false);
    if let Err(e) = window.show() {
        nofocus::cancel_pending_creation(window.window());
        log::warn!("[Strip] no window: {e}");
        return;
    }
    wait_native(0);
}
fn wait_native(attempts: u32) {
    let Some(window) = with(|s| s.window.clone_strong()) else { return };
    if nofocus::handle(window.window()) != 0 {
        nofocus::park(window.window());
        nofocus::allow_focus(window.window(), false);
        with(|s| s.ready = true);
    } else if attempts < 120 {
        Timer::single_shot(Duration::from_millis(16), move || wait_native(attempts + 1));
    } else {
        nofocus::cancel_pending_creation(window.window());
        let _ = window.hide();
        log::warn!("[Strip] the window was not created");
    }
}
pub fn shutdown() {
    let strip = STRIP.with(|s| s.borrow_mut().take());
    if let Some(s) = strip {
        s.ticker.stop();
        s.settle.stop();
        nofocus::cancel_pending_creation(s.window.window());
        let _ = s.window.hide();
    }
}

/// The hotkey: opens the strip, or closes it.
pub fn toggle() {
    match with(|s| (s.ready, s.open)) {
        Some((true, false)) => open(),
        Some((true, true)) => close(true),
        _ => log::warn!("[Strip] its window is not there (yet)."),
    }
}
fn open() {
    if nofocus::exclusive_fullscreen() {
        log::info!("[Strip] exclusive-fullscreen app running: nothing can be shown above it.");
        return;
    }
    let before = nofocus::foreground();
    let Some((window, Some(ctx))) = with(|s| {
        s.settle.stop();
        s.open = true;
        s.before = before.0;
        (s.window.clone_strong(), s.ctx.upgrade())
    }) else {
        return;
    };
    sync();
    look_for_devices();
    let s = ctx.settings();
    window.set_at_x(s.strip_x.clamp(0.0, 1.0) as f32);
    window.set_at_y(s.strip_y.clamp(0.0, 1.0) as f32);
    window.set_dim(s.strip_dim && nofocus::sees_through());
    window.set_current(-1);
    window.set_menu(0);
    nofocus::allow_focus(window.window(), hud::desktop_recorded());
    place();
    nofocus::show_no_activate(window.window());
    let taken = nofocus::activate(window.window());
    window.set_shown(true);
    window.window().request_redraw();
    log::info!(
        "[Strip] opened above pid {}; keyboard and mouse {}.",
        before.1,
        if taken { "taken" } else { "NOT given by the system" }
    );
    // moved to a screen with another scale: the size is right one turn later
    Timer::single_shot(Duration::from_millis(30), place);
    let ticker = with(|s| s.ticker.clone());
    if let Some(t) = ticker {
        t.start(TimerMode::Repeated, Duration::from_millis(200), sync);
    }
}
/// `back`: the keyboard returns to the window that had it.
fn close(back: bool) {
    let Some((window, before, settle)) = with(|s| {
        if !s.open {
            return None;
        }
        s.open = false;
        s.ticker.stop();
        Some((s.window.clone_strong(), s.before, s.settle.clone()))
    })
    .flatten() else {
        return;
    };
    window.set_shown(false);
    window.window().request_redraw();
    if back && nofocus::is_active(window.window()) {
        let returned = nofocus::give_back(before);
        log::info!(
            "[Strip] closed; keyboard {}.",
            if returned { "returned" } else { "not returned: that window is gone" }
        );
    } else {
        log::info!("[Strip] closed.");
    }
    settle.start(TimerMode::SingleShot, SETTLE, move || nofocus::park(window.window()));
}
/// Alt+Tab or a click on another screen: another window is in front already, the strip only leaves.
fn lost_focus() {
    if with(|s| s.open && !nofocus::is_active(s.window.window())) == Some(true) {
        close(false);
    }
}

fn sync() {
    let Some((window, ui, ctx, just_saved)) = with(|s| {
        let saved = s.saved_until.is_some_and(|t| Instant::now() < t);
        (s.window.clone_strong(), s.ui.upgrade(), s.ctx.upgrade(), saved)
    }) else {
        return;
    };
    let (Some(ui), Some(ctx)) = (ui, ctx) else { return };
    let vm = ui.global::<MainVM>();
    let s = ctx.settings();
    let now = Now {
        recording: vm.get_is_recording(),
        starting: vm.get_is_starting(),
        paused: vm.get_is_paused(),
        saving: vm.get_is_saving(),
        just_saved,
        buffer: vm.get_buffer_status().into(),
        target: vm.get_has_capture_target().then(|| vm.get_capture_target_name().into()),
        mic_off: main_vm::mic_off(),
        own_sound: vm.get_is_recording()
            && if s.audio_mode_by_target {
                !hud::desktop_recorded()
            } else {
                s.audio_capture_mode.as_deref() == Some("apps")
            },
    };
    apply(&window, &now, s.mic_enabled);
}
/// A key for the strip's window only, never to Windows (`--gpu-check`).
pub fn press(key: slint::SharedString) {
    use slint::platform::WindowEvent;
    let Some(window) = with(|s| s.window.clone_strong()) else { return };
    window.window().dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
    window.window().dispatch_event(WindowEvent::KeyReleased { text: key });
}
/// A replay is on the disk: its tile says so for a moment.
pub fn replay_saved() {
    with(|s| s.saved_until = Some(Instant::now() + SAVED));
}
fn activate(tile: i32) {
    let Some(ui) = with(|s| s.ui.upgrade()).flatten() else { return };
    let vm = ui.global::<MainVM>();
    let later = |f: fn(&MainVM)| {
        let ui = ui.as_weak();
        Timer::single_shot(AFTER_CLOSE, move || {
            if let Some(ui) = ui.upgrade() {
                f(&ui.global::<MainVM>());
            }
        });
    };
    match tile {
        RECORD if vm.get_is_starting() => {}
        RECORD if vm.get_is_recording() => vm.invoke_toggle_recording(),
        RECORD => {
            // the game comes back in front first: Lag records the window that is
            close(true);
            later(|vm| {
                if !vm.get_is_recording() && !vm.get_is_starting() {
                    vm.invoke_toggle_recording();
                }
            });
        }
        SAVE => vm.invoke_save_replay(),
        SCREENSHOT => {
            close(true);
            later(|vm| vm.invoke_take_screenshot());
        }
        MIC if with(|s| s.window.get_mic_available()) == Some(true) => main_vm::toggle_mic(),
        OPEN_LAG => {
            close(false);
            vm.invoke_show_main_window();
        }
        _ => {}
    }
    sync();
}

/// The window covers the screen of the window that was in front; the strip is where the owner left it.
fn place() {
    let Some((window, before)) = with(|s| (s.window.clone_strong(), s.before)) else { return };
    let Some((x, y, width, height)) = nofocus::cover_screen(window.window(), before) else { return };
    let scale = window.window().scale_factor();
    window.set_free_x(x as f32 / scale);
    window.set_free_y(y as f32 / scale);
    window.set_free_width(width as f32 / scale);
    window.set_free_height(height as f32 / scale);
}
/// Dragged to another place: it opens there from now on, on every screen.
fn placed() {
    let Some((window, Some(ctx))) = with(|s| (s.window.clone_strong(), s.ctx.upgrade())) else { return };
    // four digits are finer than a pixel and keep settings.json readable
    let short = |v: f32| (f64::from(v).clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0;
    let (x, y) = (short(window.get_at_x()), short(window.get_at_y()));
    ctx.update_settings(|s| {
        s.strip_x = x;
        s.strip_y = y;
    });
}

/// What can be recorded from: (id, name), the first is Windows' default device (an empty id).
#[derive(Default)]
struct Lists {
    mics: Vec<(String, String)>,
    outputs: Vec<(String, String)>,
}
/// Asks Windows on another thread; the lists are there when the owner opens one.
fn look_for_devices() {
    std::thread::spawn(|| {
        let of = |d: Vec<lag_core::hardware::MicrophoneInfo>| d.into_iter().map(|d| (d.id, d.name)).collect::<Vec<_>>();
        let lists = Lists { mics: of(settings::microphones()), outputs: of(settings::outputs()) };
        let _ = slint::invoke_from_event_loop(move || {
            let Some((window, Some(ctx))) = with(|s| {
                s.lists = lists;
                (s.window.clone_strong(), s.ctx.upgrade())
            }) else {
                return;
            };
            let names = |of: fn(&Lists) -> &Vec<(String, String)>| {
                with(|s| of(&s.lists).iter().map(|d| d.1.clone().into()).collect::<Vec<slint::SharedString>>())
                    .unwrap_or_default()
            };
            window.set_mics(model(names(|l| &l.mics)));
            window.set_outputs(model(names(|l| &l.outputs)));
            show_chosen(&window, &ctx.settings());
        });
    });
}
fn model(names: Vec<slint::SharedString>) -> slint::ModelRc<slint::SharedString> {
    Rc::new(slint::VecModel::from(names)).into()
}
/// The row of a saved device; not connected (or none saved) = Windows' default, which is what is recorded then.
fn row_of(devices: &[(String, String)], saved: &Option<String>) -> i32 {
    devices.iter().position(|d| Some(&d.0) == saved.as_ref()).unwrap_or(0) as i32
}
fn show_chosen(window: &GameStripWindow, settings: &SettingsData) {
    with(|s| {
        window.set_mic_chosen(if settings.mic_enabled { row_of(&s.lists.mics, &settings.microphone_id) } else { -1 });
        window.set_output_chosen(row_of(&s.lists.outputs, &settings.system_audio_device_id));
    });
}
/// A device from an open list: saved like in Settings, and the running recording moves over to it (main_vm.rs).
fn choose(menu: i32, row: i32) {
    let Some((window, ctx, Some((id, name)))) = with(|s| {
        let list = if menu == 1 { &s.lists.mics } else { &s.lists.outputs };
        let device = usize::try_from(row).ok().and_then(|r| list.get(r)).cloned();
        (s.window.clone_strong(), s.ctx.upgrade(), device)
    }) else {
        return;
    };
    let Some(ctx) = ctx else { return };
    log::info!("[Strip] {} chosen: '{name}'.", if menu == 1 { "microphone" } else { "output to record" });
    ctx.update_settings(|s| {
        if menu == 1 {
            s.microphone_id = Some(id);
            // choosing one means it is wanted, also when the microphone was off in Settings
            s.mic_enabled = true;
        } else {
            s.system_audio_device_id = Some(id);
        }
    });
    show_chosen(&window, &ctx.settings());
    sync();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_replay_tile_follows_the_recording() {
        // compared through `tr`: another test may switch the language meanwhile
        let idle = view(&Now::default());
        assert_eq!(
            (idle.record.as_str(), idle.target.as_str()),
            (tr("Strip_Record").as_str(), tr("Strip_Idle").as_str())
        );
        assert!(!idle.save_filled && !idle.save_enabled);
        let rec = Now {
            recording: true,
            buffer: "1:05 / 2:00".into(),
            target: Some("Counter-Strike 2".into()),
            ..Now::default()
        };
        let v = view(&rec);
        assert_eq!(
            (v.record.as_str(), v.target.as_str(), v.save.as_str()),
            (tr("Strip_Stop").as_str(), "Counter-Strike 2", save_text("1:05").as_str())
        );
        assert!(v.save_filled && v.save_enabled);
        let saving = view(&Now { saving: true, ..rec.clone() });
        assert!(saving.save_filled && !saving.save_enabled, "no second save on top of the first");
        assert_eq!(view(&Now { just_saved: true, ..rec.clone() }).save, tr("Strip_Saved"));
        assert_eq!(view(&Now { mic_off: true, ..rec }).mic, tr("Strip_MicOff"));
    }
    #[test]
    fn an_unplugged_device_shows_as_the_default_one() {
        let d = |id: &str| (id.to_owned(), id.to_uppercase());
        let list = [d(""), d("usb"), d("headset")];
        for (saved, row) in [(None, 0), (Some(""), 0), (Some("headset"), 2), (Some("unplugged"), 0)] {
            assert_eq!(row_of(&list, &saved.map(str::to_owned)), row, "{saved:?}");
        }
        assert_eq!(row_of(&[], &Some("usb".into())), 0, "the list is not there yet");
    }
}
