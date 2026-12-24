//! Port of `App.axaml.cs`: tray, hotkey, HUD and startup service wiring.
use crate::{app_ctx::AppCtx, AppWindow, ComponentHandle};
use std::{cell::RefCell, rc::Rc};

pub mod autoscroll;
pub mod autostart;
pub mod frame;
pub mod hotkeys;
pub mod hud;
#[cfg(target_os = "linux")]
use crate::services::toast::natural_size as overlay_size;
#[cfg(target_os = "linux")]
pub mod desktop_entry;
#[cfg(target_os = "linux")]
pub mod parent;
#[cfg(windows)]
pub mod shortcut_icon;
pub mod strip;
#[cfg(target_os = "linux")]
pub mod surface;
pub use crate::services::nofocus;
pub mod fade_cover;
pub mod tray;
pub mod updater;
pub mod window_geometry;

thread_local! {
    static SERVICES: RefCell<Option<Services>> = const { RefCell::new(None) };
}
struct Services {
    _tray: Option<tray::Tray>,
    _hotkeys: std::rc::Rc<hotkeys::Hotkeys>,
    _hud: Rc<hud::Hud>,
    _update_timer: slint::Timer,
}

pub fn init(ui: &crate::AppWindow, ctx: &Rc<AppCtx>) {
    SERVICES.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let tray = match tray::Tray::new(ui, ctx) {
            Ok(tray) => Some(tray),
            Err(e) => {
                log::warn!("Tray menu localization failed: {e}");
                None
            }
        };
        let hotkeys = hotkeys::install(ui, ctx);
        listen_outside(ui, ctx);
        let hud = hud::Hud::new(ctx);
        slint::Timer::single_shot(std::time::Duration::ZERO, crate::services::toast::prepare);
        strip::init(ui, ctx);
        autostart::init(ctx);
        let update_timer = slint::Timer::default();
        // download a newer Lag for the next start (the splash's own check, when it ran, is still going or done)
        update_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(3), updater::background_fetch);
        if ctx.settings().start_minimized {
            frame::start_hidden(ui);
        }
        *slot.borrow_mut() = Some(Services { _tray: tray, _hotkeys: hotkeys, _hud: hud, _update_timer: update_timer });
    });
}

/// `Lag --do save` and the like, from a key of the desktop or a script.
fn listen_outside(ui: &AppWindow, ctx: &Rc<AppCtx>) {
    let sink = hotkeys::sink(ui);
    let ui = ui.as_weak();
    // the context stays on this thread: the command finds it here
    thread_local! { static CTX: RefCell<std::rc::Weak<AppCtx>> = const { RefCell::new(std::rc::Weak::new()) }; }
    CTX.with(|c| *c.borrow_mut() = Rc::downgrade(ctx));
    lag_service::remote::listen(move |command| {
        if let Some(action) = hotkeys::ACTIONS.iter().position(|a| *a == command) {
            return hotkeys::dispatch(&sink, action);
        }
        if command == lag_service::remote::SETTINGS {
            lag_service::on_main(|| {
                if let Some(ctx) = CTX.with(|c| c.borrow().upgrade()) {
                    ctx.update_settings(|s| *s = crate::startup::load_settings());
                }
            });
            return;
        }
        let ui = ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui.upgrade() {
                ui.global::<crate::MainVM>().invoke_show_main_window();
            }
        });
    });
}

/// Drops tray/hotkeys/HUD NOW, while their worker threads are alive. Must run before main returns: left in
/// the thread-local, they are dropped during process exit AFTER Windows has killed those threads, and
/// `Hotkeys::drop` joining a killed thread panics ("threads should not terminate unexpectedly") -> abort.
pub fn shutdown() {
    crate::services::toast::shutdown();
    strip::shutdown();
    SERVICES.with(|s| {
        s.borrow_mut().take();
    });
}

/// Starts a new Lag (it waits for this one to close) and exits this one: a new interface theme takes effect.
pub fn restart() {
    match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--after-restart").spawn()) {
        Ok(_) => exit(),
        Err(e) => log::warn!("[Shutdown] restart failed: {e}"),
    }
}

/// C# TrayIcon_ExitClicked / ExitWatchdog. Also used after an updater handoff.
pub fn exit() {
    // Watchdog (C# ExitWatchdog): only for a hung teardown. Longer than the bounded recorder stop (3 s) in
    // main, so it never kills the encoder mid-stop; TerminateProcess skips thread-local destructors.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(6000));
        log::warn!("[Shutdown] watchdog: teardown hung, terminating.");
        log::logger().flush();
        crate::system::end_process();
    });
    tray::flush_settings();
    SERVICES.with(|s| {
        s.borrow_mut().take();
    });
    let _ = slint::quit_event_loop();
}
