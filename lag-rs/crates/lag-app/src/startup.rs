//! Startup helpers (Program.cs): logging, settings, the splash.

use lag_core::settings::SettingsData;
pub fn init_logging() -> Option<lag_core::filelog::LogGuard> {
    let opts = lag_core::filelog::Options::for_user()?;
    lag_core::filelog::FileLog::install(opts).ok()
}

pub fn load_settings() -> SettingsData {
    let path = lag_core::settings::default_path();
    let loaded = path.as_deref().and_then(|p| SettingsData::load(p).ok().flatten());
    let existed = loaded.is_some();
    let mut settings = loaded.unwrap_or_default();
    // 2.1.2: System becomes the main theme once (new users, and users 2.0 put on GTA VI); later choices stick
    if settings.introduce_system_theme(!existed) | settings.retire_themes() && existed {
        if let Some(p) = path.as_deref() {
            if let Err(e) = settings.save(p) {
                log::warn!("[Settings] could not save the theme switch: {e}");
            }
        }
    }
    settings
}

/// Startup splash (ui/splash.slint), centred on the monitor under the cursor. None if it cannot be created.
pub fn show_splash(settings: &lag_core::settings::SettingsData) -> Option<crate::SplashWindow> {
    use crate::ComponentHandle;
    let splash = crate::SplashWindow::new().ok()?;
    splash.set_theme_mode(settings.theme.as_deref().unwrap_or("dark").into());
    splash.set_text(lag_core::i18n::tr("Splash_Starting").into());
    // the window's size (ui/splash.slint)
    if let Some((x, y)) = crate::system::splash_position(300.0, 340.0) {
        splash.window().set_position(slint::PhysicalPosition::new(x, y));
    }
    if let Err(e) = splash.show() {
        log::warn!("[Startup] splash failed: {e}");
        return None;
    }
    Some(splash)
}

/// Statistics (lag_service::stats) of the real app only; its settings follow. Until the user has heard of the anonymous
/// count nothing is counted: told once, when the window is there to be seen.
pub fn statistics(ui: &crate::AppWindow, ctx: &std::rc::Rc<crate::app_ctx::AppCtx>) {
    use crate::ComponentHandle;
    use lag_service::stats;
    stats::start(&ctx.settings(), stats::Face::Window);
    ctx.on_settings_changed(stats::settings_changed);
    let timer = std::rc::Rc::new(slint::Timer::default());
    let (weak, own) = (ui.as_weak(), timer.clone());
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(3), move || {
        if weak.upgrade().is_some_and(|ui| ui.window().is_visible() && !ui.window().is_minimized()) {
            if stats::news() {
                let text = |key| lag_core::i18n::tr(key).to_string();
                crate::services::toast::show(text("Telemetry_Notice"), text("Telemetry_Notice_Desc"), "check-circle", "Accent");
                stats::told();
            }
            own.stop();
        }
    });
}
