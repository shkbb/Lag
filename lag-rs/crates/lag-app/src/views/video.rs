//! The video inside the window's own scene (Linux). mpv draws into a texture right before Slint draws the window
//! (`on_render`, called from the window's one rendering notifier in shell/autoscroll.rs); the page shows the texture as
//! an image. The mpv workers (`player/worker.rs`, `editor/worker.rs`) hand their engine over with `offer` and `wait`
//! before a file is opened: without a place to draw, mpv would play the sound alone.
use crate::{AppWindow, ComponentHandle, EditorVM, PlayerVM};
use lag_player::{render::Display, scene::SceneVideo, MpvPlayer};
use slint::{BorrowedOpenGLTextureBuilder, GraphicsAPI, RenderingState};
use std::{
    cell::RefCell,
    ffi::{c_void, CStr},
    sync::{Arc, Condvar, Mutex, Weak},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Player = 1,
    Editor = 2,
}
const OUTPUTS: [Output; 2] = [Output::Player, Output::Editor];
impl Output {
    fn index(self) -> usize {
        self as usize - 1
    }
}

/// The engine whose picture is wanted, and whether it has a place to draw.
struct Offered {
    player: Weak<MpvPlayer>,
    drawing: bool,
    /// The place was lost and came back (the window was hidden): the video has to be switched on again.
    lost: bool,
}
static OFFERED: Mutex<[Offered; 2]> =
    Mutex::new([const { Offered { player: Weak::new(), drawing: false, lost: false } }; 2]);
static CHANGED: Condvar = Condvar::new();
static WINDOW: Mutex<Option<crate::Weak<AppWindow>>> = Mutex::new(None);

struct Screen {
    player: Weak<MpvPlayer>,
    video: Option<SceneVideo>,
    size: (u32, u32),
    /// The editor keeps the old picture away until the new clip is ready.
    shown: bool,
    given: bool,
}
thread_local! {
    static SCREENS: RefCell<[Screen; 2]> = const {
        RefCell::new([const { Screen { player: Weak::new(), video: None, size: (0, 0), shown: true, given: false } }; 2])
    };
}

fn offered() -> std::sync::MutexGuard<'static, [Offered; 2]> {
    OFFERED.lock().unwrap_or_else(|e| e.into_inner())
}
/// Any thread: the window draws a frame (and with it the video).
fn redraw() {
    let Some(window) = WINDOW.lock().ok().and_then(|w| w.clone()) else { return };
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = window.upgrade() {
            ui.window().request_redraw();
        }
    });
}
/// mpv's worker: this engine draws into `output` from now on.
pub fn offer(output: Output, player: &Arc<MpvPlayer>) {
    offered()[output.index()] = Offered { player: Arc::downgrade(player), drawing: false, lost: false };
    redraw();
}
/// mpv's worker, before a file is opened: waits (shortly) until the window has given the engine a place to draw.
pub fn wait(output: Output) {
    redraw();
    let limit = Duration::from_secs(3);
    let waited = CHANGED.wait_timeout_while(offered(), limit, |o| !o[output.index()].drawing);
    if waited.is_ok_and(|(_, t)| t.timed_out()) {
        log::warn!("[Video] the window has not drawn: {output:?} opens the file without a picture.");
    }
}
/// The picture's size in physical pixels, 0 x 0 while its page is not shown.
pub fn set_size(ui: &AppWindow, output: Output, size: (u32, u32)) {
    let changed = SCREENS.with(|s| std::mem::replace(&mut s.borrow_mut()[output.index()].size, size) != size);
    if changed {
        ui.window().request_redraw();
    }
}
pub fn show(output: Output, shown: bool) {
    SCREENS.with(|s| s.borrow_mut()[output.index()].shown = shown);
}

fn set_image(ui: &AppWindow, output: Output, image: slint::Image) {
    match output {
        Output::Player => ui.global::<PlayerVM>().set_frame(image),
        Output::Editor => ui.global::<EditorVM>().set_video_image(image),
    }
}
fn display(ui: &AppWindow) -> Display {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    let handle = ui.window().window_handle();
    match handle.display_handle().map(|d| d.as_raw()) {
        Ok(RawDisplayHandle::Wayland(d)) => Display::Wayland(d.display.as_ptr()),
        Ok(RawDisplayHandle::Xlib(d)) => d.display.map_or(Display::Unknown, |d| Display::X11(d.as_ptr())),
        _ => Display::Unknown,
    }
}

/// The main window is about to be drawn, was drawn, or loses its GL context.
pub fn on_render(ui: &AppWindow, state: &RenderingState, api: &GraphicsAPI) {
    match state {
        RenderingState::RenderingSetup => {
            if let Ok(mut window) = WINDOW.lock() {
                *window = Some(ui.as_weak());
            }
        }
        RenderingState::BeforeRendering => {
            let GraphicsAPI::NativeOpenGL { get_proc_address } = api else { return };
            for output in OUTPUTS {
                draw(ui, output, &|name| get_proc_address(name));
            }
        }
        RenderingState::AfterRendering => SCREENS.with(|s| {
            for video in s.borrow().iter().filter(|s| s.size.0 > 0).filter_map(|s| s.video.as_ref()) {
                video.report_swap();
            }
        }),
        RenderingState::RenderingTeardown => {
            for output in OUTPUTS {
                close(ui, output);
                offered()[output.index()].lost = true;
            }
        }
        _ => {}
    }
}
fn close(ui: &AppWindow, output: Output) {
    let old = SCREENS.with(|s| {
        let screen = &mut s.borrow_mut()[output.index()];
        screen.given = false;
        screen.video.take()
    });
    if let Some(video) = old {
        set_image(ui, output, slint::Image::default());
        // SAFETY: the window's GL context is current (called from its notifier); the page forgot the texture.
        unsafe { video.destroy() };
    }
    offered()[output.index()].drawing = false;
}
fn draw(ui: &AppWindow, output: Output, loader: &dyn Fn(&CStr) -> *const c_void) {
    let wanted = offered()[output.index()].player.clone();
    if !SCREENS.with(|s| s.borrow()[output.index()].player.ptr_eq(&wanted)) {
        close(ui, output);
        SCREENS.with(|s| s.borrow_mut()[output.index()].player = wanted.clone());
        if let Some(player) = wanted.upgrade() {
            open(ui, output, &player, loader);
        }
    } else if SCREENS.with(|s| s.borrow()[output.index()].video.is_none()) {
        // the window was hidden and is back
        if let Some(player) = wanted.upgrade().filter(|_| offered()[output.index()].lost) {
            open(ui, output, &player, loader);
        }
    }
    let drawn = SCREENS.with(|s| {
        let screen = &mut s.borrow_mut()[output.index()];
        let video = screen.video.as_mut()?;
        // SAFETY: called from the window's notifier with its GL context current.
        match unsafe { video.draw(screen.size) } {
            Ok(frame) => {
                let clear = !screen.shown && screen.given;
                let frame = frame.filter(|_| screen.shown);
                screen.given = frame.is_some() || (screen.given && !clear);
                Some((frame, clear))
            }
            Err(e) => {
                log::warn!("[Video] {output:?}: {e}");
                None
            }
        }
    });
    match drawn {
        Some((Some((texture, (width, height))), _)) => {
            // SAFETY: the texture lives until `close` or the next size, and both give the page another image first.
            let image = unsafe {
                BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(texture, (width, height).into()).build()
            };
            set_image(ui, output, image);
        }
        Some((None, true)) => set_image(ui, output, slint::Image::default()),
        _ => {}
    }
}
fn open(ui: &AppWindow, output: Output, player: &Arc<MpvPlayer>, loader: &dyn Fn(&CStr) -> *const c_void) {
    // SAFETY: called from the window's notifier with its GL context current; `redraw` only asks for a frame.
    match unsafe { SceneVideo::new(player, loader, display(ui), redraw) } {
        Ok(video) => {
            log::info!("[Video] {output:?} draws into the window.");
            SCREENS.with(|s| s.borrow_mut()[output.index()].video = Some(video));
            let again = {
                let mut offered = offered();
                let it = &mut offered[output.index()];
                it.drawing = true;
                std::mem::take(&mut it.lost)
            };
            CHANGED.notify_all();
            if again {
                // mpv gave the video up with the old window; never ask it on the thread that draws
                let player = player.clone();
                std::thread::spawn(move || player.command(&["set", "vid", "auto"]));
            }
        }
        Err(e) => log::error!("[Video] {output:?} cannot draw into the window: {e}"),
    }
}
