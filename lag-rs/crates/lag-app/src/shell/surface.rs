//! Lag's windows above a game on Linux (the notification, the statistics, the strip). An ordinary window cannot stay
//! above a full-screen game there, choose its place or refuse the keyboard, so these are drawn by Slint's software
//! renderer into a surface of Lag's own: a layer-shell surface on Wayland (`surface/wayland.rs`: KDE, Sway, Hyprland),
//! an unmanaged window on X11 (`surface/x11.rs`: X11 desktops, and GNOME through Xwayland).
//! `nofocus.rs` is what the rest of Lag calls.
use crate::ui_twin::rt::TwinComponent;
use i_slint_core::window::WindowAdapter;
use slint::{
    platform::{
        software_renderer::{PhysicalRegion, PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer},
        PointerEventButton, Renderer, WindowEvent,
    },
    LogicalPosition, PhysicalSize, SharedString, Timer, WindowSize,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

#[path = "surface/wayland.rs"]
mod wayland;
#[path = "surface/x11.rs"]
mod x11;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// The top right corner, physical pixels from the edges.
    Corner(i32),
    /// Physical pixels from the top left corner of the screen.
    At(i32, i32),
    /// The whole screen.
    Cover,
}
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    place: Place,
    /// Physical pixels.
    size: (u32, u32),
    scale: f32,
    /// The mouse goes through to what is below.
    click_through: bool,
    keyboard: bool,
}
/// What the desktop tells about a surface. Positions are logical pixels.
enum Event {
    /// May be drawn now; the size in logical pixels when the desktop chose it.
    Ready(Option<(u32, u32)>),
    /// The last picture is on the screen, the next one may follow.
    Frame,
    Closed,
    Scale(f32),
    Pointer(Option<(f32, f32)>),
    Button(PointerEventButton, bool),
    Scroll(f32, f32),
    Key(SharedString, bool),
    Focus(bool),
}
trait Desktop {
    /// The size in physical pixels and the scale of the main screen.
    fn screen(&self) -> (u32, u32, f32);
    /// The size of `Place::Cover` where it is known before the surface is shown; else `Event::Ready` tells it.
    fn cover(&self) -> Option<(u32, u32)> {
        None
    }
    /// Shows the surface or changes how it is shown.
    fn show(&self, id: usize, layout: &Layout);
    fn hide(&self, id: usize);
    /// False: the desktop still reads the older pictures, try again after the next `Frame`.
    fn present(&self, id: usize, pixels: &[PremultipliedRgbaColor], size: (u32, u32), changed: &PhysicalRegion)
        -> bool;
    fn take_keyboard(&self, id: usize) -> bool;
    /// Whether what is below shows through a half transparent picture.
    fn sees_through(&self) -> bool {
        true
    }
}

fn desktop() -> Option<Rc<dyn Desktop>> {
    thread_local! { static DESKTOP: OnceCell<Option<Rc<dyn Desktop>>> = const { OnceCell::new() }; }
    DESKTOP.with(|d| d.get_or_init(connect).clone())
}
/// Checks without a desktop draw these as ordinary windows into a picture.
fn headless() -> bool {
    cfg!(test) || std::env::args().any(|a| matches!(a.as_str(), "--ui-check" | "--snapshot" | "--editor-shots"))
}
fn connect() -> Option<Rc<dyn Desktop>> {
    if headless() {
        return None;
    }
    // LAG_OVERLAY=x11: another way when the desktop's own layer misbehaves
    if std::env::var("LAG_OVERLAY").as_deref() != Ok("x11") {
        match wayland::connect() {
            Ok(it) => return Some(it),
            Err(e) => log::info!("[Overlay] not through Wayland: {e}"),
        }
    }
    match x11::connect() {
        Ok(it) => Some(it),
        Err(e) => {
            log::warn!("[Overlay] nothing can be shown above other windows here: {e}");
            None
        }
    }
}

pub struct Surface {
    id: usize,
    window: slint::Window,
    renderer: SoftwareRenderer,
    desktop: Rc<dyn Desktop>,
    layout: Cell<Layout>,
    pixels: RefCell<Vec<PremultipliedRgbaColor>>,
    /// The size the renderer drew last: a new size is drawn from scratch.
    drawn: Cell<(u32, u32)>,
    shown: Cell<bool>,
    ready: Cell<bool>,
    dirty: Cell<bool>,
    planned: Cell<bool>,
    /// A picture is on its way to the screen.
    waiting: Cell<bool>,
    focused: Cell<bool>,
    pointer: Cell<LogicalPosition>,
}
thread_local! { static SURFACES: RefCell<Vec<Weak<Surface>>> = const { RefCell::new(Vec::new()) }; }

/// A window above everything else, not shown yet. None where the desktop has no way to do it: an ordinary window would
/// take the keyboard, stand among the programs and hide behind the game.
pub fn make<T: TwinComponent>() -> Result<T, slint::PlatformError> {
    match desktop() {
        Some(desktop) => T::new_on(&Surface::new(desktop).window),
        None if headless() => T::new(),
        None => Err("the desktop shows nothing above other windows".into()),
    }
}
pub fn of(window: &slint::Window) -> Option<Rc<Surface>> {
    SURFACES.with(|s| s.borrow().iter().filter_map(Weak::upgrade).find(|s| std::ptr::eq(&s.window, window)))
}
pub fn sees_through() -> bool {
    desktop().is_none_or(|d| d.sees_through())
}
pub fn screen() -> Option<(u32, u32, f32)> {
    desktop().map(|d| d.screen())
}
/// Events of the desktop, already on the UI thread and with nothing borrowed.
fn deliver(events: Vec<(usize, Event)>) {
    for (id, event) in events {
        if let Some(surface) = SURFACES.with(|s| s.borrow().get(id).and_then(Weak::upgrade)) {
            surface.on_event(event);
        }
    }
}

impl Surface {
    fn new(desktop: Rc<dyn Desktop>) -> Rc<Self> {
        let scale = desktop.screen().2;
        let layout = Layout { place: Place::Corner(0), size: (1, 1), scale, click_through: false, keyboard: false };
        let id = SURFACES.with(|s| s.borrow().len());
        let it = Rc::new_cyclic(|me: &Weak<Self>| Self {
            id,
            window: slint::Window::new(me.clone()),
            renderer: SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::ReusedBuffer),
            desktop,
            layout: Cell::new(layout),
            pixels: RefCell::default(),
            drawn: Cell::default(),
            shown: Cell::default(),
            ready: Cell::default(),
            dirty: Cell::new(true),
            planned: Cell::default(),
            waiting: Cell::default(),
            focused: Cell::default(),
            pointer: Cell::default(),
        });
        SURFACES.with(|s| s.borrow_mut().push(Rc::downgrade(&it)));
        it.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        it
    }
    fn change(&self, change: impl FnOnce(&mut Layout)) {
        let mut layout = self.layout.get();
        change(&mut layout);
        if self.layout.replace(layout) != layout && self.shown.get() {
            self.desktop.show(self.id, &layout);
        }
    }
    pub fn place(&self, place: Place) {
        self.change(|l| l.place = place);
        if let Some(size) = self.desktop.cover().filter(|size| place == Place::Cover && *size != self.layout.get().size)
        {
            self.resize(size);
        }
    }
    pub fn input(&self, click_through: bool, keyboard: bool) {
        self.change(|l| (l.click_through, l.keyboard) = (click_through, keyboard));
    }
    pub fn show(&self) {
        if !self.shown.replace(true) {
            self.waiting.set(false);
            self.dirty.set(true);
            self.desktop.show(self.id, &self.layout.get());
        }
    }
    pub fn hide(&self) {
        if self.shown.replace(false) {
            self.ready.set(false);
            self.focus(false);
            self.desktop.hide(self.id);
        }
    }
    pub fn take_keyboard(&self) -> bool {
        self.desktop.take_keyboard(self.id)
    }
    pub fn focused(&self) -> bool {
        self.focused.get()
    }
    fn focus(&self, focused: bool) {
        if self.focused.replace(focused) != focused {
            self.window.dispatch_event(WindowEvent::WindowActiveChanged(focused));
        }
    }
    fn resize(&self, size: (u32, u32)) {
        self.change(|l| l.size = size);
        let logical = PhysicalSize::new(size.0, size.1).to_logical(self.window.scale_factor());
        self.window.dispatch_event(WindowEvent::Resized { size: logical });
        self.plan();
    }
    fn on_event(&self, event: Event) {
        let window = &self.window;
        match event {
            Event::Ready(size) => {
                self.ready.set(true);
                if let Some((w, h)) = size {
                    let scale = self.layout.get().scale;
                    let real = ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32);
                    if real != self.layout.get().size {
                        self.resize(real);
                    }
                }
                self.dirty.set(true);
                self.draw();
            }
            Event::Frame => {
                self.waiting.set(false);
                if self.dirty.get() || window.has_active_animations() {
                    self.draw();
                }
            }
            Event::Closed => self.hide(),
            Event::Scale(scale) => {
                let old = self.layout.get();
                if old.scale != scale {
                    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
                    let to = |v: u32| (v as f32 / old.scale * scale).round() as u32;
                    self.layout.set(Layout { scale, ..old });
                    self.resize((to(old.size.0), to(old.size.1)));
                }
            }
            Event::Pointer(Some((x, y))) => {
                let position = LogicalPosition::new(x, y);
                self.pointer.set(position);
                window.dispatch_event(WindowEvent::PointerMoved { position });
            }
            Event::Pointer(None) => window.dispatch_event(WindowEvent::PointerExited),
            Event::Button(button, down) => {
                let position = self.pointer.get();
                window.dispatch_event(if down {
                    WindowEvent::PointerPressed { position, button }
                } else {
                    WindowEvent::PointerReleased { position, button }
                });
            }
            Event::Scroll(delta_x, delta_y) => {
                window.dispatch_event(WindowEvent::PointerScrolled { position: self.pointer.get(), delta_x, delta_y })
            }
            Event::Key(text, true) => window.dispatch_event(WindowEvent::KeyPressed { text }),
            Event::Key(text, false) => window.dispatch_event(WindowEvent::KeyReleased { text }),
            Event::Focus(focused) => self.focus(focused),
        }
    }
    /// Draws on one of the next turns of the event loop: several changes are one picture.
    fn plan(&self) {
        self.dirty.set(true);
        if self.ready.get() && !self.waiting.get() && !self.planned.replace(true) {
            let id = self.id;
            Timer::single_shot(Duration::ZERO, move || {
                if let Some(it) = SURFACES.with(|s| s.borrow().get(id).and_then(Weak::upgrade)) {
                    it.planned.set(false);
                    it.draw();
                }
            });
        }
    }
    fn draw(&self) {
        let size = self.layout.get().size;
        if !self.ready.get() || self.waiting.get() || size.0 == 0 || size.1 == 0 {
            return;
        }
        let context = i_slint_core::window::WindowInner::from_pub(&self.window).context();
        i_slint_core::animations::update_animations(i_slint_core::animations::Instant::now(context));
        self.dirty.set(false);
        let mut pixels = self.pixels.borrow_mut();
        let anew = self.drawn.replace(size) != size;
        if anew {
            pixels.clear();
            pixels.resize(size.0 as usize * size.1 as usize, PremultipliedRgbaColor::default());
            self.renderer.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        }
        let changed = self.renderer.render(&mut pixels, size.0 as usize);
        if anew {
            self.renderer.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
        }
        self.waiting.set(true);
        if !self.desktop.present(self.id, &pixels, size, &changed) {
            // drawn, but not shown: the whole picture goes out next time
            self.drawn.set((0, 0));
            self.waiting.set(false);
            self.dirty.set(true);
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        if self.shown.get() {
            self.desktop.hide(self.id);
        }
    }
}
impl WindowAdapter for Surface {
    fn window(&self) -> &slint::Window {
        &self.window
    }
    /// `Surface::show` shows it; for Slint the window is there as soon as it is asked for.
    fn set_visible(&self, visible: bool) -> Result<(), slint::PlatformError> {
        if !visible {
            self.hide();
        }
        Ok(())
    }
    fn set_position(&self, position: slint::WindowPosition) {
        let p = position.to_physical(self.window.scale_factor());
        self.place(Place::At(p.x, p.y));
    }
    fn set_size(&self, size: WindowSize) {
        let size = size.to_physical(self.window.scale_factor());
        if (size.width, size.height) != self.layout.get().size {
            self.resize((size.width, size.height));
        }
    }
    fn size(&self) -> PhysicalSize {
        let (w, h) = self.layout.get().size;
        PhysicalSize::new(w, h)
    }
    fn request_redraw(&self) {
        self.plan();
    }
    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
}

/// BGRA, the byte order of both systems' pictures.
fn copy(pixels: &[PremultipliedRgbaColor], out: &mut [u8]) {
    for (to, from) in out.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        *to = [from.blue, from.green, from.red, from.alpha];
    }
}
/// The keys Lag's overlays react to, by their number in Linux' input system (the same on every layout).
fn key(code: u32) -> Option<SharedString> {
    use slint::platform::Key;
    Some(match code {
        1 => Key::Escape.into(),
        15 => Key::Tab.into(),
        28 | 96 => Key::Return.into(),
        57 => " ".into(),
        103 => Key::UpArrow.into(),
        105 => Key::LeftArrow.into(),
        106 => Key::RightArrow.into(),
        108 => Key::DownArrow.into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_go_out_in_the_order_of_the_desktops() {
        let mut out = [0; 8];
        copy(&[PremultipliedRgbaColor { red: 1, green: 2, blue: 3, alpha: 4 }; 2], &mut out);
        assert_eq!(out, [3, 2, 1, 4, 3, 2, 1, 4]);
    }
    #[test]
    fn checks_never_reach_a_desktop() {
        assert!(desktop().is_none());
    }
}
