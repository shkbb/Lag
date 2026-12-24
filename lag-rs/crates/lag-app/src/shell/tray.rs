//! Port of `App.axaml` tray menu and `App.axaml.cs` tray handlers/localization. The menu is our own Slint
//! window (ui/tray_menu.slint) styled like the app, as C#'s Avalonia-rendered tray menu was.
use crate::{app_ctx::AppCtx, AppWindow, MainVM, Page, Tr, TrayMenuWindow};
use crate::ComponentHandle;
use std::{
    cell::RefCell,
    io::Cursor,
    rc::{Rc, Weak},
};

#[cfg(windows)]
#[path = "tray/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "tray/linux.rs"]
mod os;

/// What the user did with the icon.
#[allow(dead_code)] // each system has its own half
pub(super) enum Event {
    Open,
    /// The menu was asked for at this place of the screen (Windows; a Linux desktop shows the menu itself).
    Menu(i32, i32),
    /// An entry of a menu the desktop shows: its action (`act`).
    Act(i32),
}
/// One entry of the menu, for a desktop that draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub action: i32,
    pub label: String,
    pub enabled: bool,
}

/// An entry of the menu, on the UI thread.
type Act = Rc<dyn Fn(i32)>;
thread_local! { static ACT: RefCell<Option<Act>> = const { RefCell::new(None) }; }
thread_local! { static CONTEXT: RefCell<Weak<AppCtx>> = const { RefCell::new(Weak::new()) }; }
pub(super) fn flush_settings() {
    CONTEXT.with(|c| {
        if let Some(ctx) = c.borrow().upgrade() {
            ctx.flush_settings();
        }
    });
}

pub struct Tray {
    _icon: Rc<os::Icon>,
    _menu: Option<TrayMenuWindow>,
}

/// Which drawing of the app icon the current theme uses (tools/make_theme_icons.py makes the variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconStyle {
    Dark,
    Light,
    /// Winter theme: a night-blue tile, a mark of ice.
    Winter,
}

impl IconStyle {
    /// The style for the main window's resolved theme ("system" included).
    pub(crate) fn of(ui: &AppWindow) -> Self {
        if ui.get_is_winter_theme() {
            Self::Winter
        } else if ui.get_is_dark_theme() {
            Self::Dark
        } else {
            Self::Light
        }
    }
}

/// The app icon for the theme, as the hand-drawn entry of `size` px (or the nearest larger one) from the .ico.
/// Owner, 2026-11-17: the icon follows the theme (light = cream + bronze); and the small sizes must be the
/// .ico's own drawings - a 256 px image scaled to 32 made the outer arrow too thin.
pub(crate) fn themed_icon_rgba(style: IconStyle, size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let bytes: &[u8] = match style {
        IconStyle::Dark => include_bytes!("../../../../../InstantReplay/Assets/icon.ico"),
        IconStyle::Light => include_bytes!("../../assets/icon-light.ico"),
        IconStyle::Winter => include_bytes!("../../assets/icon-winter.ico"),
    };
    let dir = ico::IconDir::read(Cursor::new(bytes)).ok()?;
    let entry = dir
        .entries()
        .iter()
        .filter(|e| e.width() >= size)
        .min_by_key(|e| e.width())
        .or_else(|| dir.entries().iter().max_by_key(|e| e.width()))?;
    let image = entry.decode().ok()?;
    Some((image.rgba_data().to_vec(), image.width(), image.height()))
}

impl Tray {
    pub fn new(ui: &AppWindow, ctx: &Rc<AppCtx>) -> Result<Self, Box<dyn std::error::Error>> {
        CONTEXT.with(|c| *c.borrow_mut() = Rc::downgrade(ctx));
        let style = IconStyle::of(ui);
        // a desktop that draws the menu itself needs no window for it: even hidden, GNOME would list it
        let menu = cfg!(windows).then(TrayMenuWindow::new).transpose()?;
        let menu_weak = menu.as_ref().map(|m| m.as_weak());
        let act: Act = {
            let (weak, ctx) = (ui.as_weak(), ctx.clone());
            Rc::new(move |action| {
                if let Some(ui) = weak.upgrade() {
                    activate(&ui, &ctx, action);
                }
            })
        };
        ACT.set(Some(act.clone()));
        let icon = {
            let (weak, menu_w) = (ui.as_weak(), menu_weak.clone());
            Rc::new(os::Icon::new(style, move |event| {
                let (weak, menu_w) = (weak.clone(), menu_w.clone());
                let _ = slint::invoke_from_event_loop(move || match event {
                    Event::Open => {
                        if let Some(ui) = weak.upgrade() {
                            ui.global::<MainVM>().invoke_show_main_window();
                        }
                    }
                    Event::Menu(x, y) => {
                        if let (Some(m), Some(ui)) = (menu_w.and_then(|m| m.upgrade()), weak.upgrade()) {
                            sync_recording(&m, &ui);
                            os::show_menu_at(&m, x, y);
                        }
                    }
                    Event::Act(action) => {
                        if let Some(act) = ACT.with_borrow(Clone::clone) {
                            act(action);
                        }
                    }
                });
            })?)
        };
        // Tray + window icons follow the RESOLVED theme. Owner, 2026-11-17: with "System" the icon stayed light -
        // the theme was read once at startup, before the window knew the Windows theme. A 1 s watcher keeps both
        // icons on the current theme (also when Windows itself switches light/dark), and retries the window icon
        // until the window has an HWND (start minimized).
        let icon_style = Rc::new(std::cell::Cell::new(style));
        let window_style: Rc<std::cell::Cell<Option<IconStyle>>> = Rc::new(std::cell::Cell::new(None));
        let sync_icons: Rc<dyn Fn()> = {
            let (ui_w, tray_w) = (ui.as_weak(), Rc::downgrade(&icon));
            let (icon_style, window_style) = (icon_style.clone(), window_style.clone());
            Rc::new(move || {
                let (Some(ui), Some(tray)) = (ui_w.upgrade(), tray_w.upgrade()) else { return };
                let style = IconStyle::of(&ui);
                // the taskbar button (from the Start-menu shortcut); the worker skips a style already applied
                #[cfg(windows)]
                super::shortcut_icon::follow(style);
                if style != icon_style.get() && tray.set_style(style) {
                    icon_style.set(style);
                }
                tray.set_items(items(&ui));
                if window_style.get() != Some(style) && super::frame::set_icon(&ui, style) {
                    window_style.set(Some(style));
                }
            })
        };
        {
            let menu_w = menu_weak.clone();
            let weak = ui.as_weak();
            let watch = Rc::new(slint::Timer::default());
            let keep = watch.clone();
            let tick = sync_icons.clone();
            watch.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
                let _ = &keep;
                tick();
                if let (Some(m), Some(ui)) = (menu_w.as_ref().and_then(|m| m.upgrade()), weak.upgrade()) {
                    if m.window().is_visible() {
                        sync_recording(&m, &ui);
                    }
                }
            });
            sync_icons();
        }

        if let Some(menu) = &menu {
            menu.global::<Tr>().on_t(|key, _rev| lag_core::i18n::tr(&key).into());
            menu.set_theme_mode(ctx.settings().theme.as_deref().unwrap_or("dark").into());
            menu.set_custom_theme(crate::themes::active() != crate::themes::BUILTIN);
            let menu_w = menu.as_weak();
            menu.on_activate(move |action| {
                if let Some(m) = menu_w.upgrade() {
                    let _ = m.hide();
                }
                act(action);
            });
            // close on focus loss, like any menu
            use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
            let menu_w = menu.as_weak();
            menu.window().on_winit_window_event(move |_, event| {
                if matches!(event, winit::event::WindowEvent::Focused(false)) {
                    if let Some(m) = menu_w.upgrade() {
                        let _ = m.hide();
                    }
                }
                EventResult::Propagate
            });
        }

        let language = RefCell::new(ctx.settings().language);
        ctx.on_settings_changed(move |s| {
            // the main window resolves the theme ("system" included) once its theme-mode property is updated
            let sync_icons = sync_icons.clone();
            slint::Timer::single_shot(std::time::Duration::from_millis(50), move || sync_icons());
            if let Some(m) = menu_weak.as_ref().and_then(|m| m.upgrade()) {
                m.set_theme_mode(s.theme.as_deref().unwrap_or("dark").into());
                if *language.borrow() != s.language {
                    *language.borrow_mut() = s.language.clone();
                    lag_core::i18n::set_language(s.language.as_deref().unwrap_or("en"));
                    let tr = m.global::<Tr>();
                    tr.set_rev(tr.get_rev().wrapping_add(1));
                }
            }
        });
        Ok(Self { _icon: icon, _menu: menu })
    }
}

fn activate(ui: &AppWindow, ctx: &Rc<AppCtx>, action: i32) {
    let vm = ui.global::<MainVM>();
    match action {
        0 => vm.invoke_save_replay(),
        1 => {
            vm.invoke_navigate(Page::Library);
            vm.invoke_show_main_window();
        }
        2 => vm.invoke_show_main_window(),
        3 => super::exit(),
        4 => {
            ctx.update_settings(|s| s.ui_theme = None);
            ctx.flush_settings();
            super::restart();
        }
        // A hotkey may have changed the state while the menu was open.
        5 | 6 if !vm.get_is_starting() && vm.get_is_recording() == (action == 6) => {
            vm.invoke_toggle_recording();
        }
        _ => {}
    }
}
fn sync_recording(menu: &TrayMenuWindow, ui: &AppWindow) {
    let vm = ui.global::<MainVM>();
    menu.set_recording(vm.get_is_recording());
    menu.set_starting(vm.get_is_starting());
}

/// The entries of ui/tray_menu.slint, for a desktop that draws the menu itself.
fn items(ui: &AppWindow) -> Vec<Item> {
    let vm = ui.global::<MainVM>();
    let (recording, starting) = (vm.get_is_recording(), vm.get_is_starting());
    let record = match (starting, recording) {
        (true, _) => "Status_Starting",
        (_, true) => "Btn_StopRecording",
        _ => "Btn_StartRecording",
    };
    let mut items = vec![
        (if recording { 6 } else { 5 }, record),
        (0, "Tray_SaveReplay"),
        (1, "Tray_OpenLibrary"),
        (2, "Tray_Open"),
    ];
    if crate::themes::active() != crate::themes::BUILTIN {
        items.push((4, "Tray_DefaultUi"));
    }
    items.push((3, "Tray_Exit"));
    let label = |key| lag_core::i18n::tr(key).into();
    items
        .into_iter()
        .map(|(action, key)| Item { action, label: label(key), enabled: !starting || action != 5 })
        .collect()
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(menu) = &self._menu {
            let _ = menu.hide();
        }
    }
}
