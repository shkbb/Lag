//! The player's 33 ms tick: worker messages, overlay/cursor idle in fullscreen, keyboard focus, fade-in.

use super::*;

pub(super) fn run(ui: &AppWindow, page: PlayerPage, events: mpsc::Receiver<Message>) {
    let PlayerPage {
        commands,
        latest_gen,
        session,
        host,
        logical_rect,
        fs_transition,
        overlay_pinned,
        fade_timer,
        fade_in_pending,
        cover_applied_at,
        ensure_native_host,
        ..
    } = page;
    let weak = ui.as_weak();
    let timer = Rc::new(slint::Timer::default());
    let keep_timer = timer.clone();
    ui.global::<PlayerVM>().on_frame_step({
        let tx = commands.clone();
        move || {
            let _ = &keep_timer;
            let _ = tx.send(Command::Step);
        }
    });

    let weak_timer = Rc::downgrade(&timer);
    let mut was_visible = true;
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(33), move || {
        // Prepare the child HWND before the first Load, as in 2.2.3.
        ensure_native_host();
        let Some(ui) = weak.upgrade() else { return };
        let vm = ui.global::<PlayerVM>();
        let mvm = ui.global::<MainVM>();
        let shown = ui.window().is_visible() && !ui.window().is_minimized();
        if let Some(timer) = weak_timer.upgrade() {
            let interval = Duration::from_millis(if shown { 33 } else { 400 });
            if timer.interval() != interval {
                timer.set_interval(interval);
            }
        }
        let page_visible = shown && mvm.get_current_page() == Page::Player;
        if was_visible && !page_visible {
            let gen = session.borrow_mut().begin_stop();
            latest_gen.store(gen, Ordering::Release);
            let _ = commands.send(Command::Stop);
            vm.set_is_playing(false);
            vm.set_is_loading(false);
        }
        let just_hidden = was_visible && !page_visible;
        was_visible = page_visible;

        for message in events.try_iter() {
            match message {
                Message::LoadStarted(gen) => {
                    session.borrow_mut().on_worker_load_started(gen);
                }
                Message::Event(event_gen, event) => {
                    let dragging = vm.get_dragging();
                    let delta = session.borrow_mut().apply_event(event_gen, &event, dragging);
                    if delta.applied {
                        let s = session.borrow();
                        vm.set_is_loading(s.is_loading);
                        vm.set_is_playing(s.is_playing);
                        vm.set_position(s.norm_position);
                        vm.set_audio_track_count(s.audio_track_count);
                        vm.set_discord_track(s.discord_track);
                        vm.set_error(s.error.as_str().into());
                        if delta.select_default_track {
                            let _ = commands.send(Command::Track(0));
                        }
                    }
                }
                Message::Still(gen, path, pixels) => {
                    let s = session.borrow();
                    if gen == s.load_gen && vm.get_path() == path {
                        if let Some(pixels) = pixels {
                            vm.set_image(pixels.into_image());
                        } else {
                            log::warn!("[Player] Failed to load screenshot: {path}");
                        }
                    }
                }
            }
        }

        // Lift the fullscreen cover once the window has settled and the video (if any) is back on screen.
        if fade_in_pending.get() {
            let since = cover_applied_at.get().map(|t| t.elapsed()).unwrap_or_default();
            let video_back = host.borrow().as_ref().is_some_and(|h| h.video_visible())
                || !vm.get_has_clip()
                || vm.get_is_image()
                || !page_visible;
            let settled = !fs_transition.get() && since >= Duration::from_millis(140);
            if (settled && video_back) || since >= Duration::from_millis(1500) {
                fade_in_pending.set(false);
                let step = Cell::new(0i64);
                let timer = fade_timer.clone();
                fade_timer.start(slint::TimerMode::Repeated, Duration::from_millis(15), move || {
                    let n = step.get() + 1;
                    step.set(n);
                    let a = 255 - 255 * n.min(FADE_IN_STEPS) / FADE_IN_STEPS;
                    crate::shell::fade_cover::set_alpha(a as u8);
                    if n >= FADE_IN_STEPS {
                        timer.stop();
                        crate::shell::fade_cover::hide();
                    }
                });
            }
        }
        // Nothing to draw while the player page is not on screen (tray, minimized, other page, game in
        // front): skip the per-tick overlay/property sync, but run it once on the hide transition so the
        // surface and the overlay window actually get hidden.
        if !page_visible && !just_hidden {
            return;
        }
        if !vm.get_is_image() {
            vm.set_time_text(session.borrow().time_display().into());
        }

        if let Some(h) = host.borrow().as_ref() {
            h.check_cursor_auto_hide(&ui, overlay_pinned.get());
            h.follow_pointer(&ui, session.borrow().is_playing, overlay_pinned.get());
            sync_controls(&ui, &h.controls(&ui));
            let ready = session.borrow().video_ready;
            h.sync(&ui, logical_rect.get(), fs_transition.get(), ready);
        }
    });
}
