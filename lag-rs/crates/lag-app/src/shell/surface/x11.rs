//! `surface.rs` on X11 (and on GNOME, whose Wayland has no layers, through Xwayland): a window the window manager
//! does not manage, so nothing moves it, gives it the keyboard or puts it below a full-screen game.
use super::{copy, deliver, key, Desktop, Event, Layout, Place};
use slint::platform::{
    software_renderer::{PhysicalRegion, PremultipliedRgbaColor},
    PointerEventButton,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        randr::ConnectionExt as _,
        shape::{self, ConnectionExt as _},
        xproto::{
            self, AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
            InputFocus, PropMode, StackMode, VisualClass, WindowClass,
        },
        Event as Said,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

type Failure = Box<dyn std::error::Error>;

/// x, y, width, height.
type Part = (i16, i16, u16, u16);

struct Shown {
    window: xproto::Window,
    pen: xproto::Gcontext,
    size: (u32, u32),
    line: Vec<u8>,
    /// What is left of the window where nothing mixes the windows; None: all of it.
    cut: Option<Vec<Part>>,
}
struct X11 {
    connection: Arc<RustConnection>,
    root: xproto::Window,
    /// 32 bits: with transparency.
    visual: xproto::Visualid,
    colors: xproto::Colormap,
    /// x, y, width, height of the main screen.
    screen: (i32, i32, u32, u32),
    scale: f32,
    shown: RefCell<HashMap<usize, Shown>>,
    /// Owned by the program that mixes the windows (a compositor). KDE stops it while a game runs.
    mixer: xproto::Atom,
    mixed: Cell<(bool, Option<Instant>)>,
}
thread_local! { static DESKTOP: RefCell<std::rc::Weak<X11>> = const { RefCell::new(std::rc::Weak::new()) }; }

pub(super) fn connect() -> Result<Rc<dyn Desktop>, Failure> {
    let (connection, number) = x11rb::connect(None)?;
    let screen = connection.setup().roots.get(number).ok_or("no screen")?.clone();
    let root = screen.root;
    let visual = screen.allowed_depths.iter().find(|d| d.depth == 32);
    let visual = visual.and_then(|d| d.visuals.iter().find(|v| v.class == VisualClass::TRUE_COLOR));
    let visual = visual.ok_or("no transparent windows")?.visual_id;
    let colors = connection.generate_id()?;
    connection.create_colormap(xproto::ColormapAlloc::NONE, colors, root, visual)?.check()?;
    let monitors = connection.randr_get_monitors(root, true).ok().and_then(|c| c.reply().ok());
    let main = monitors.and_then(|m| m.monitors.iter().find(|m| m.primary).or(m.monitors.first()).cloned());
    let area = main.map_or((0, 0, screen.width_in_pixels.into(), screen.height_in_pixels.into()), |m| {
        (m.x.into(), m.y.into(), m.width.into(), m.height.into())
    });
    let dpi = x11rb::resource_manager::new_from_default(&connection).ok();
    let dpi = dpi.and_then(|d| d.get_value::<f32>("Xft.dpi", "").ok().flatten());
    let mixer = connection.intern_atom(false, format!("_NET_WM_CM_S{number}").as_bytes())?.reply()?.atom;
    let connection = Arc::new(connection);
    let it = Rc::new(X11 {
        connection: connection.clone(),
        root,
        visual,
        colors,
        screen: area,
        scale: (dpi.unwrap_or(96.0) / 96.0).clamp(1.0, 4.0),
        shown: RefCell::default(),
        mixer,
        mixed: Cell::default(),
    });
    DESKTOP.with(|d| *d.borrow_mut() = Rc::downgrade(&it));
    std::thread::Builder::new().name("LagOverlay".into()).spawn(move || {
        while let Ok(said) = connection.wait_for_event() {
            let heard = slint::invoke_from_event_loop(move || {
                if let Some(it) = DESKTOP.with(|d| d.borrow().upgrade()) {
                    it.heard(&said);
                }
            });
            if heard.is_err() {
                return;
            }
        }
        log::warn!("[Overlay] the X server hung up.");
    })?;
    log::info!("[Overlay] through X11, screen {area:?}.");
    Ok(it)
}

impl X11 {
    fn atom(&self, name: &str) -> Result<u32, Failure> {
        Ok(self.connection.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }
    /// Asked at most twice a second.
    fn is_mixed(&self) -> bool {
        let (mixed, asked) = self.mixed.get();
        if asked.is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
            return mixed;
        }
        let owner = self.connection.get_selection_owner(self.mixer).ok().and_then(|o| o.reply().ok());
        let mixed = owner.is_none_or(|o| o.owner != x11rb::NONE);
        self.mixed.set((mixed, Some(Instant::now())));
        mixed
    }
    fn place(&self, layout: &Layout) -> (i32, i32, u32, u32) {
        let (x, y, w, h) = self.screen;
        match layout.place {
            Place::Corner(inset) => {
                (x + w as i32 - layout.size.0 as i32 - inset, y + inset, layout.size.0.max(1), layout.size.1.max(1))
            }
            Place::At(left, top) => (x + left, y + top, layout.size.0.max(1), layout.size.1.max(1)),
            Place::Cover => (x, y, w, h),
        }
    }
    fn try_show(&self, id: usize, layout: &Layout) -> Result<(), Failure> {
        let c = &self.connection;
        let (x, y, w, h) = self.place(layout);
        let known = self.shown.borrow().get(&id).map(|s| s.window);
        let window = match known {
            Some(window) => {
                let to = ConfigureWindowAux::new().x(x).y(y).width(w).height(h).stack_mode(StackMode::ABOVE);
                c.configure_window(window, &to)?;
                window
            }
            None => {
                let window = c.generate_id()?;
                let look = CreateWindowAux::new()
                    .background_pixel(0)
                    .border_pixel(0)
                    .colormap(self.colors)
                    .override_redirect(1)
                    .event_mask(
                        EventMask::EXPOSURE
                            | EventMask::POINTER_MOTION
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE
                            | EventMask::LEAVE_WINDOW
                            | EventMask::KEY_PRESS
                            | EventMask::KEY_RELEASE
                            | EventMask::FOCUS_CHANGE,
                    );
                let class = WindowClass::INPUT_OUTPUT;
                c.create_window(
                    32,
                    window,
                    self.root,
                    x as i16,
                    y as i16,
                    w as u16,
                    h as u16,
                    0,
                    class,
                    self.visual,
                    &look,
                )?
                .check()?;
                c.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"lag\0Lag\0")?;
                // what it is, for the program that mixes the windows
                let (kind, value) = (self.atom("_NET_WM_WINDOW_TYPE")?, self.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION")?);
                c.change_property32(PropMode::REPLACE, window, kind, AtomEnum::ATOM, &[value])?;
                let pen = c.generate_id()?;
                c.create_gc(pen, window, &CreateGCAux::new())?;
                self.shown.borrow_mut().insert(id, Shown { window, pen, size: (0, 0), line: Vec::new(), cut: None });
                window
            }
        };
        if layout.click_through {
            let (set, kind) = (shape::SO::SET, shape::SK::INPUT);
            c.shape_rectangles(set, kind, xproto::ClipOrdering::UNSORTED, window, 0, 0, &[])?;
        } else {
            c.shape_mask(shape::SO::SET, shape::SK::INPUT, window, 0, 0, x11rb::NONE)?;
        }
        if known.is_none() {
            c.map_window(window)?;
        }
        c.flush()?;
        Ok(())
    }
    fn heard(&self, said: &Said) {
        let of = |window| self.shown.borrow().iter().find(|(_, s)| s.window == window).map(|(id, _)| *id);
        let at = |x: i16, y: i16| Event::Pointer(Some((f32::from(x) / self.scale, f32::from(y) / self.scale)));
        let mut events = Vec::new();
        let mut tell = |window, event| events.extend(of(window).map(|id| (id, event)));
        match said {
            Said::Expose(e) if e.count == 0 => tell(e.window, Event::Ready(None)),
            Said::MotionNotify(e) => tell(e.event, at(e.event_x, e.event_y)),
            Said::LeaveNotify(e) => tell(e.event, Event::Pointer(None)),
            Said::ButtonPress(e) | Said::ButtonRelease(e) => {
                let down = matches!(said, Said::ButtonPress(_));
                tell(e.event, at(e.event_x, e.event_y));
                match e.detail {
                    1 => tell(e.event, Event::Button(PointerEventButton::Left, down)),
                    2 => tell(e.event, Event::Button(PointerEventButton::Middle, down)),
                    3 => tell(e.event, Event::Button(PointerEventButton::Right, down)),
                    4 if down => tell(e.event, Event::Scroll(0.0, 60.0)),
                    5 if down => tell(e.event, Event::Scroll(0.0, -60.0)),
                    _ => {}
                }
            }
            Said::KeyPress(e) | Said::KeyRelease(e) => {
                // X counts the keys from 8
                if let Some(text) = key(u32::from(e.detail).saturating_sub(8)) {
                    tell(e.event, Event::Key(text, matches!(said, Said::KeyPress(_))));
                }
            }
            Said::FocusIn(e) => tell(e.event, Event::Focus(true)),
            Said::FocusOut(e) => tell(e.event, Event::Focus(false)),
            Said::Error(e) => log::warn!("[Overlay] X11: {e:?}"),
            _ => {}
        }
        deliver(events);
    }
}
/// The parts of a picture that are more there than not, from top to bottom.
fn solid(pixels: &[PremultipliedRgbaColor], width: usize) -> Vec<Part> {
    let mut all: Vec<Part> = Vec::new();
    // where the parts of the row above begin
    let mut above = 0;
    for (y, row) in pixels.chunks_exact(width.max(1)).enumerate() {
        let start = all.len();
        let mut x = 0;
        while let Some(from) = row[x..].iter().position(|p| p.alpha >= 128).map(|n| x + n) {
            x = row[from..].iter().position(|p| p.alpha < 128).map_or(width, |n| from + n);
            all.push((from as i16, y as i16, (x - from) as u16, 1));
        }
        let (old, new) = all[above..].split_at(start - above);
        let goes_on = |a: &Part, b: &Part| (a.0, a.2) == (b.0, b.2) && a.1 as usize + usize::from(a.3) == y;
        if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| goes_on(a, b)) {
            all.truncate(start);
            all[above..].iter_mut().for_each(|part| part.3 += 1);
        } else {
            above = start;
        }
    }
    all
}
impl Desktop for X11 {
    fn sees_through(&self) -> bool {
        self.is_mixed()
    }
    fn screen(&self) -> (u32, u32, f32) {
        (self.screen.2, self.screen.3, self.scale)
    }
    fn cover(&self) -> Option<(u32, u32)> {
        Some((self.screen.2, self.screen.3))
    }
    fn show(&self, id: usize, layout: &Layout) {
        if let Err(e) = self.try_show(id, layout) {
            log::warn!("[Overlay] not shown: {e}");
        }
    }
    fn hide(&self, id: usize) {
        if let Some(old) = self.shown.borrow_mut().remove(&id) {
            let _ = self.connection.free_gc(old.pen);
            let _ = self.connection.destroy_window(old.window);
            let _ = self.connection.flush();
        }
    }
    fn present(
        &self,
        id: usize,
        pixels: &[PremultipliedRgbaColor],
        size: (u32, u32),
        changed: &PhysicalRegion,
    ) -> bool {
        let mut shown = self.shown.borrow_mut();
        let Some(it) = shown.get_mut(&id) else { return false };
        let c = &self.connection;
        let whole = it.size != size;
        it.size = size;
        let (at, part) = (changed.bounding_box_origin(), changed.bounding_box_size());
        let (x, y, w, h) =
            if whole { (0, 0, size.0, size.1) } else { (at.x as u32, at.y as u32, part.width, part.height) };
        if w > 0 && h > 0 {
            // one request holds only so much: the picture goes out in strips
            let room = c.maximum_request_bytes().min(4 << 20) - 64;
            let rows = (room / (w as usize * 4)).max(1) as u32;
            for top in (y..y + h).step_by(rows as usize) {
                let count = rows.min(y + h - top);
                it.line.resize(w as usize * 4 * count as usize, 0);
                for (row, out) in (top..top + count).zip(it.line.chunks_exact_mut(w as usize * 4)) {
                    let from = (row * size.0 + x) as usize;
                    copy(&pixels[from..from + w as usize], out);
                }
                let format = xproto::ImageFormat::Z_PIXMAP;
                let _ = c.put_image(
                    format,
                    it.window,
                    it.pen,
                    w as u16,
                    count as u16,
                    x as i16,
                    top as i16,
                    0,
                    32,
                    &it.line,
                );
            }
        }
        // without a compositor every pixel hides what is below: the empty ones are cut out of the window
        let cut = (!self.is_mixed()).then(|| solid(pixels, size.0 as usize));
        if it.cut != cut {
            let (set, kind) = (shape::SO::SET, shape::SK::BOUNDING);
            let _ = match &cut {
                Some(rest) => {
                    let part = |&(x, y, width, height): &Part| xproto::Rectangle { x, y, width, height };
                    let rest: Vec<_> = rest.iter().map(part).collect();
                    c.shape_rectangles(set, kind, xproto::ClipOrdering::YX_BANDED, it.window, 0, 0, &rest)
                }
                None => c.shape_mask(set, kind, it.window, 0, 0, x11rb::NONE),
            };
            it.cut = cut;
        }
        let _ = c.flush();
        // X tells nothing about finished pictures: about sixty a second
        slint::Timer::single_shot(Duration::from_millis(16), move || deliver(vec![(id, Event::Frame)]));
        true
    }
    fn take_keyboard(&self, id: usize) -> bool {
        let Some(window) = self.shown.borrow().get(&id).map(|s| s.window) else { return false };
        // the window that has the keyboard now gets it back when this one goes
        let asked = self.connection.set_input_focus(InputFocus::POINTER_ROOT, window, x11rb::CURRENT_TIME);
        asked.ok().is_some_and(|a| a.check().is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_cut_to_what_is_drawn() {
        let picture = |rows: &[&str]| -> Vec<PremultipliedRgbaColor> {
            let dot = |c| PremultipliedRgbaColor { alpha: if c == '#' { 255 } else { 90 }, ..Default::default() };
            rows.iter().flat_map(|r| r.chars().map(dot)).collect()
        };
        let parts = |rows: &[&str]| solid(&picture(rows), rows[0].len());
        assert_eq!(parts(&[" ## ", "####", "####", " ## "]), [(1, 0, 2, 1), (0, 1, 4, 2), (1, 3, 2, 1)]);
        assert_eq!(parts(&["# #", "# #", "   ", "# #"]), [(0, 0, 1, 2), (2, 0, 1, 2), (0, 3, 1, 1), (2, 3, 1, 1)]);
        assert_eq!(parts(&["  ", "  "]), []);
    }
}
