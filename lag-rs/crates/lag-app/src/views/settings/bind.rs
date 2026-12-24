//! The settings page's controls: tabs, choices, toggles, numbers, overlay boxes, presets, hotkey capture,
//! buttons (folder, logs, diagnostics, updates).

use super::*;

pub(super) fn bind_controls(ui: &AppWindow, ctx: &Rc<AppCtx>, state: &Rc<RefCell<State>>) {
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_select_tab(move |tab| {
        if let Some(ui) = weak.upgrade() {
            let mut st = st.borrow_mut();
            st.tab = tab.clamp(0, 5);
            ui.global::<SettingsVM>().set_tab(st.tab);
            ui.global::<SettingsVM>().set_hear_yourself(false);
            crate::shell::hotkeys::cancel();
            st.capture.clear();
            ui.global::<SettingsVM>().set_capture_id("".into());
            st.refresh(&ui);
            if st.tab == 3 {
                c.cloud().refresh();
            }
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_choose(move |id, index| {
        if let Some(ui) = weak.upgrade() {
            if index >= 0 && id.starts_with("cloud-") {
                c.cloud().edit(|cs| super::cloud::choose(cs, &id, index as usize));
            } else if index >= 0 {
                save(&ui, &c, &st, &id, |s| choose(s, &id, index as usize));
            }
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_toggle(move |id, value| {
        if id.starts_with("cloud-") {
            c.cloud().edit(|cs| super::cloud::toggle(cs, &id, value));
        } else if let Some(ui) = weak.upgrade() {
            save(&ui, &c, &st, &id, |s| set_toggle(&mut s.settings, &id, value));
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_number(move |id, value| {
        if let Some(ui) = weak.upgrade() {
            save(&ui, &c, &st, &id, |s| set_number(s, &id, value));
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_text(move |id, value| {
        if id == "theme-new" {
            // the name typed for a new theme (not saved anywhere; kept while the page lives)
            st.borrow_mut().theme_new_name = value.to_string();
            return;
        }
        if let (Some(ui), Ok(v)) = (weak.upgrade(), value.parse::<f32>()) {
            save(&ui, &c, &st, &id, |s| set_number(s, &id, v));
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_commit_overlay(move |i, x, y, scale| {
        if let Some(ui) = weak.upgrade() {
            save(&ui, &c, &st, "overlay-layout", |st| {
                let s = &mut st.settings;
                let (xx, yy, ss, min, max) = match i {
                    0 => (&mut s.webcam_x, &mut s.webcam_y, &mut s.webcam_scale, 0.06, 0.45),
                    1 => (&mut s.keys_x, &mut s.keys_y, &mut s.keys_scale, 0.06, 0.42),
                    _ => (&mut s.stats_x, &mut s.stats_y, &mut s.stats_scale, 0.02, 0.10),
                };
                *xx = finite(x as f64, 0., 1., 0.5);
                *yy = finite(y as f64, 0., 1., 0.5);
                *ss = finite(scale as f64, min, max, min);
            });
        }
    });
    let (st, weak) = (state.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_screen_grab(move |i| {
        if let Some(ui) = weak.upgrade() {
            st.borrow_mut().grab_screen(i.max(0) as usize);
            st.borrow().show_screens(&ui);
        }
    });
    let (st, weak) = (state.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_screen_drag(move |edges, dx, dy| {
        if let Some(ui) = weak.upgrade() {
            st.borrow_mut().drag_screen(edges, dx as f64, dy as f64);
            st.borrow().show_screens(&ui);
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_screen_drop(move || {
        if let Some(ui) = weak.upgrade() {
            let dragged = st.borrow_mut().drop_screen();
            if let Some(settings) = dragged {
                save(&ui, &c, &st, "screens", |st| st.settings = settings);
            }
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_apply_preset(move |i| {
        if let Some(ui) = weak.upgrade() {
            let preset = {
                let st = st.borrow();
                st.hardware
                    .as_ref()
                    .and_then(|h| INTENTS.get(i as usize).map(|intent| presets::resolve(*intent, &h.profile)))
            };
            if let Some(p) = preset {
                save(&ui, &c, &st, "preset", |st| {
                    st.applying_preset = true;
                    apply_preset_choices(st, p);
                    st.applying_preset = false;
                });
            }
        }
    });
    let (st, weak) = (state.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_acknowledge(move || {
        st.borrow_mut().acknowledged = true;
        if let Some(ui) = weak.upgrade() {
            ui.global::<SettingsVM>().set_warning(false);
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_captured(move |key, mods| {
        if let Some(ui) = weak.upgrade() {
            finish_capture(&ui, &c, &st, key.to_string(), mods.to_string());
        }
    });
    let (st, c, weak) = (state.clone(), ctx.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_action(move |id| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        match id.as_str() {
            "listen" => {
                let vm = ui.global::<SettingsVM>();
                vm.set_hear_yourself(!vm.get_hear_yourself());
            }
            "folder" => {
                let weak = ui.as_weak();
                let old = text(&st.borrow().settings.library_path).to_string();
                // Native dialog is created only by an explicit user click, never during initialization/tests.
                let (sender, receiver) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = sender.send(browse_folder(&old));
                });
                let st = st.clone();
                let c = c.clone();
                let timer = Rc::new(slint::Timer::default());
                let keep = timer.clone();
                timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
                    if let Ok(result) = receiver.try_recv() {
                        keep.stop();
                        if let (Some(path), Some(ui)) = (result, weak.upgrade()) {
                            save(&ui, &c, &st, "folder", |st| st.settings.library_path = Some(path));
                            c.request_library_refresh();
                        }
                    }
                });
            }
            other if other.starts_with("screens-") => save(&ui, &c, &st, "screens", |st| st.screen_action(other)),
            "cloud-add-google" => c.cloud().connect(),
            "cloud-add-dropbox" => c.cloud().connect_oauth(lag_cloud::ProviderKind::Dropbox),
            "cloud-add-onedrive" => c.cloud().connect_oauth(lag_cloud::ProviderKind::OneDrive),
            "cloud-cancel" => c.cloud().cancel_connect(),
            "cloud-add-folder" => {
                // a folder picker (a NAS share, a network drive, a synced folder), off the UI thread
                let (sender, receiver) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = sender.send(browse_folder(""));
                });
                let c = c.clone();
                let timer = Rc::new(slint::Timer::default());
                let keep = timer.clone();
                timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
                    if let Ok(result) = receiver.try_recv() {
                        keep.stop();
                        if let Some(path) = result {
                            c.cloud().connect_folder(&path);
                        }
                    }
                });
            }
            "cloud-add-webdav" => {
                let vm = ui.global::<SettingsVM>();
                vm.set_webdav_error("".into());
                vm.set_webdav_open(true);
            }
            other if other.starts_with("cloud-disconnect:") => {
                // the page's state is borrowed again by the change listener: take the id out first
                let index = other.rsplit(':').next().and_then(|i| i.parse::<usize>().ok());
                let id = index.and_then(|i| st.borrow().cloud.accounts.get(i).map(|a| a.settings.id.clone()));
                if let Some(id) = id {
                    c.cloud().disconnect(&id);
                }
            }
            // interface themes (docs/spec/themes.md): `theme-<what>` or `theme-<what>:<theme id>`
            other if other.starts_with("theme-") => theme_action(&ui, &c, &st, other),
            "logs" => {
                std::thread::spawn(|| {
                    if let Some(path) = lag_core::filelog::log_directory() {
                        crate::system::open_folder(&path);
                    }
                });
            }
            "diagnostics" => {
                std::thread::spawn(|| {
                    if let Err(e) = export_diagnostics() {
                        log::warn!("[Settings] diagnostics export failed: {e}");
                    }
                });
            }
            "erase-stats" => {
                let sure = st.borrow().erase_asked();
                if sure {
                    lag_service::stats::erase();
                }
                st.borrow_mut().stats_erase = (!sure).then(std::time::Instant::now);
                st.borrow().refresh(&ui);
                // the question goes away by itself
                let (st, weak) = (st.clone(), ui.as_weak());
                slint::Timer::single_shot(Duration::from_millis(5100), move || {
                    if let Some(ui) = weak.upgrade() {
                        st.borrow().refresh(&ui);
                    }
                });
            }
            "updates" => {
                st.borrow_mut().update_status = tr("Update_Checking");
                st.borrow().refresh(&ui);
                let weak = ui.as_weak();
                let mode = st.borrow().settings.theme.clone().unwrap_or_else(|| "dark".into());
                // a newer Lag downloads here with its percentage, then installs at once (LagUpdate.exe shows it)
                crate::shell::updater::manual_check(mode, move |status| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<SettingsVM>().invoke_update_status(status.into());
                    }
                });
            }
            "save-key" | "screenshot-key" | "pause-key" | "record-key" | "strip-key" | "ptt" => {
                crate::shell::hotkeys::cancel();
                st.borrow_mut().capture = id.to_string();
                ui.global::<SettingsVM>().set_capture_id(id.clone());
                let st = st.clone();
                let c = c.clone();
                let weak = ui.as_weak();
                crate::shell::hotkeys::start_capture(move |captured| {
                    if let Some(ui) = weak.upgrade() {
                        finish_capture(
                            &ui,
                            &c,
                            &st,
                            if captured.cleared { "VcUndefined".into() } else { captured.key },
                            captured.modifiers,
                        );
                    }
                });
            }
            _ => {}
        }
    });
    let (st, weak) = (state.clone(), ui.as_weak());
    ui.global::<SettingsVM>().on_update_status(move |key| {
        if let Some(ui) = weak.upgrade() {
            // "Update failed: {0}" has a slot for the C# exception text; there is none here, so it is dropped
            // (2.0.0 showed the "{0}" itself).
            st.borrow_mut().update_status = if key.is_empty() {
                String::new()
            } else {
                tr(&key).replace("{0}", "").trim_end_matches([':', ' ', '\u{a0}']).to_string()
            };
            st.borrow().refresh(&ui);
        }
    });
}

/// The Interface tab's theme buttons. `id`: `theme-new`, `theme-import`, `theme-folder`, `theme-api`,
/// `theme-restart`, or `theme-<edit|preview|export|delete|convert|use>:<theme id>` (each theme's own row).
fn theme_action(ui: &AppWindow, c: &Rc<AppCtx>, st: &Rc<RefCell<State>>, id: &str) {
    use crate::themes;
    // a theme's row id is `theme:<id>`: its buttons send `theme-<what>:theme:<id>`
    let (what, rest) = id.split_once(':').unwrap_or((id, ""));
    let theme_id = rest.strip_prefix("theme:").unwrap_or(rest);
    let theme = (!theme_id.is_empty()).then(|| themes::list().into_iter().find(|t| t.id == theme_id)).flatten();
    // the note under the row it is about
    let say = |text: String, at: &'static str, for_theme: &str| {
        let mut s = st.borrow_mut();
        s.theme_note = text;
        s.theme_note_at = at;
        s.theme_note_for = for_theme.to_owned();
    };
    let spawn = |flag: &str, t: &themes::ThemeInfo| {
        let spawned = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(flag).arg(t.location()).spawn());
        if let Err(e) = spawned {
            log::warn!("[Theme] {flag} did not start: {e}");
        }
    };
    match (what, theme) {
        ("theme-folder", _) => {
            if let Some(dir) = themes::user_dir() {
                themes::write_reference(&dir);
                std::thread::spawn(move || crate::system::open_folder(&dir));
            }
        }
        // how to write a theme in code: API.md (the reference of everything a theme can use)
        ("theme-api", _) => {
            if let Some(dir) = themes::user_dir() {
                themes::write_reference(&dir);
                let file = dir.join("API.md");
                std::thread::spawn(move || crate::system::show_in_folder(&file));
            }
        }
        ("theme-restart", _) => crate::shell::restart(),
        // a new theme under the name typed in, chosen (Lag's own interface until something is changed in it)
        ("theme-new", _) => {
            let Some(root) = themes::user_dir() else { return };
            themes::write_reference(&root);
            let typed = st.borrow().theme_new_name.trim().to_owned();
            let name = if typed.is_empty() { tr("Theme_NewName") } else { typed };
            match themes::new_from_builtin(&root, &name) {
                Ok(t) => {
                    say(i18n::format("Theme_Created", &[&t.name]).unwrap_or_default(), "theme", &t.id);
                    st.borrow_mut().theme_new_name.clear();
                    save(ui, c, st, "ui-theme", |s| s.settings.ui_theme = Some(t.id.clone()));
                }
                Err(e) => {
                    log::warn!("[Theme] new theme failed: {e}");
                    say(e, "theme-own", "");
                    st.borrow().refresh(ui);
                }
            }
        }
        ("theme-use", Some(t)) => save(ui, c, st, "ui-theme", |s| s.settings.ui_theme = Some(t.id.clone())),
        ("theme-edit", Some(t)) => spawn("--theme-editor", &t),
        ("theme-preview", Some(t)) => spawn("--theme-preview", &t),
        // a theme made as a folder before 2.2 -> one .lag file (the folder goes to the Recycle Bin)
        ("theme-convert", Some(t)) => {
            match themes::convert(&t) {
                Ok(n) => say(i18n::format("Theme_Converted", &[&n.location().display().to_string()]).unwrap_or_default(), "theme", &n.id),
                Err(e) => {
                    log::warn!("[Theme] convert failed: {e}");
                    say(e, "theme", &t.id);
                }
            }
            st.borrow().refresh(ui);
        }
        // to the Recycle Bin: a first press asks for a second one within 6 s
        ("theme-delete", Some(t)) => {
            let confirmed = st.borrow().theme_delete.as_ref().is_some_and(|(id, at)| *id == t.id && at.elapsed() < Duration::from_secs(6));
            if !confirmed {
                st.borrow_mut().theme_delete = Some((t.id.clone(), std::time::Instant::now()));
                say(i18n::format("Theme_DeleteConfirm", &[&t.name]).unwrap_or_default(), "theme", &t.id);
                st.borrow().refresh(ui);
                return;
            }
            st.borrow_mut().theme_delete = None;
            match themes::remove(&t) {
                Ok(()) => {
                    say(i18n::format("Theme_Deleted", &[&t.name]).unwrap_or_default(), "theme-own", "");
                    let chosen = st.borrow().settings.ui_theme.clone();
                    if chosen.as_deref() == Some(t.id.as_str()) {
                        save(ui, c, st, "ui-theme", |s| s.settings.ui_theme = None);
                    } else {
                        st.borrow().refresh(ui);
                    }
                }
                Err(e) => {
                    log::warn!("[Theme] delete failed: {e}");
                    say(e, "theme", &t.id);
                    st.borrow().refresh(ui);
                }
            }
        }
        ("theme-import", _) | ("theme-export", Some(_)) => {
            let export = what == "theme-export";
            let theme = (!theme_id.is_empty()).then(|| themes::list().into_iter().find(|t| t.id == theme_id)).flatten();
            let default = theme.as_ref().map(|t| format!("{}.{}", t.name, lag_theme_file::EXTENSION)).unwrap_or_default();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(pick_theme_file(export.then_some(default.as_str())));
            });
            let (st, c, weak) = (st.clone(), c.clone(), ui.as_weak());
            let timer = Rc::new(slint::Timer::default());
            let keep = timer.clone();
            timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
                let Ok(result) = receiver.try_recv() else { return };
                keep.stop();
                let (Some(file), Some(ui)) = (result, weak.upgrade()) else { return };
                let path = std::path::PathBuf::from(&file);
                let mut s = st.borrow_mut();
                if let Some(t) = theme.as_ref().filter(|_| export) {
                    s.theme_note = match themes::export(t, &path) {
                        Ok(()) => i18n::format("Theme_Exported", &[&file]).unwrap_or(file),
                        Err(e) => e,
                    };
                    s.theme_note_at = "theme";
                    s.theme_note_for = t.id.clone();
                    drop(s);
                    st.borrow().refresh(&ui);
                    return;
                }
                match themes::import(&path) {
                    Ok(t) => {
                        s.theme_note = i18n::format("Theme_Imported", &[&t.name]).unwrap_or_default();
                        s.theme_note_at = "theme";
                        s.theme_note_for = t.id.clone();
                        drop(s);
                        save(&ui, &c, &st, "ui-theme", |s| s.settings.ui_theme = Some(t.id.clone()));
                    }
                    Err(e) => {
                        log::warn!("[Theme] import of {file} failed: {e}");
                        s.theme_note = i18n::format("Theme_ImportFailed", &[&e]).unwrap_or(e);
                        s.theme_note_at = "theme-share";
                        drop(s);
                        st.borrow().refresh(&ui);
                    }
                }
            });
        }
        _ => {}
    }
}
