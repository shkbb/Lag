//! `surface.rs` on Wayland: layer-shell, a connection of its own beside the main window's.
use super::{copy, deliver, key, Desktop, Event, Layout, Place};
use slint::platform::{
    software_renderer::{PhysicalRegion, PremultipliedRgbaColor},
    PointerEventButton,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    ptr::NonNull,
    rc::Rc,
    sync::mpsc,
};
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer::WlBuffer, wl_callback::WlCallback, wl_compositor::WlCompositor, wl_keyboard, wl_output, wl_pointer,
        wl_region::WlRegion, wl_registry, wl_seat, wl_shm, wl_shm_pool::WlShmPool, wl_surface,
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::{
    wp::{
        cursor_shape::v1::client::{
            wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

/// The desktop may still read two pictures while the third is drawn.
const PICTURES: usize = 3;

#[derive(Default, Clone, Copy)]
struct Output {
    /// Physical pixels, as the screen is turned.
    size: (i32, i32),
    turned: bool,
    logical: (i32, i32),
    /// For desktops without xdg-output.
    whole: i32,
}
impl Output {
    fn pixels(&self) -> (u32, u32) {
        let (w, h) = if self.turned { (self.size.1, self.size.0) } else { self.size };
        (w.max(1) as u32, h.max(1) as u32)
    }
    fn scale(&self) -> f32 {
        if self.logical.0 > 0 && self.size.0 > 0 {
            // 1/120 is the finest step a desktop has
            return (self.pixels().0 as f32 / self.logical.0 as f32 * 120.0).round() / 120.0;
        }
        self.whole.max(1) as f32
    }
}
struct Picture {
    buffer: WlBuffer,
    memory: NonNull<u8>,
    length: usize,
    size: (u32, u32),
    busy: bool,
}
impl Drop for Picture {
    fn drop(&mut self) {
        self.buffer.destroy();
        // SAFETY: mapped by `picture` with this length, and nothing borrows it.
        unsafe { libc::munmap(self.memory.as_ptr().cast(), self.length) };
    }
}
struct Shown {
    surface: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    viewport: Option<WpViewport>,
    pictures: Vec<Picture>,
}
impl Drop for Shown {
    fn drop(&mut self) {
        if let Some(viewport) = &self.viewport {
            viewport.destroy();
        }
        self.layer.destroy();
        self.surface.destroy();
    }
}
#[derive(Default)]
struct State {
    outputs: Vec<(u32, wl_output::WlOutput, Output)>,
    xdg_output: Option<ZxdgOutputManagerV1>,
    cursors: Option<WpCursorShapeManagerV1>,
    cursor: Option<WpCursorShapeDeviceV1>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    /// The surface under the mouse, the surface with the keyboard.
    under: Option<usize>,
    typing: Option<usize>,
    shown: HashMap<usize, Shown>,
    events: Vec<(usize, Event)>,
}
struct Wayland {
    connection: Connection,
    handle: QueueHandle<State>,
    queue: RefCell<EventQueue<State>>,
    state: RefCell<State>,
    compositor: WlCompositor,
    shm: wl_shm::WlShm,
    layers: ZwlrLayerShellV1,
    viewporter: Option<WpViewporter>,
}

pub(super) fn connect() -> Result<Rc<dyn Desktop>, Box<dyn std::error::Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
    let handle = queue.handle();
    let layers: ZwlrLayerShellV1 = globals.bind(&handle, 1..=4, ())?;
    let compositor: WlCompositor = globals.bind(&handle, 4..=6, ())?;
    let shm = globals.bind(&handle, 1..=1, ())?;
    let _seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=5, ()).ok();
    let viewporter = globals.bind(&handle, 1..=1, ()).ok();
    let mut state = State {
        xdg_output: globals.bind(&handle, 1..=3, ()).ok(),
        cursors: globals.bind(&handle, 1..=1, ()).ok(),
        ..State::default()
    };
    for global in globals.contents().clone_list().iter().filter(|g| g.interface == "wl_output") {
        state.add_output(globals.registry(), global.name, global.version, &handle);
    }
    // the screens, then their sizes in the desktop's units
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    let it = Rc::new(Wayland {
        connection: connection.clone(),
        handle,
        queue: RefCell::new(queue),
        state: RefCell::new(state),
        compositor,
        shm,
        layers,
        viewporter,
    });
    let weak = Rc::downgrade(&it);
    READ.with(|r| {
        *r.borrow_mut() = Some(Box::new(move || weak.upgrade().is_some_and(|it| it.read())));
    });
    std::thread::Builder::new().name("LagOverlay".into()).spawn(move || watch(&connection))?;
    log::info!("[Overlay] through the desktop's layer shell.");
    Ok(it)
}
thread_local! {
    /// The UI thread's side of `watch`. False: the desktop is gone.
    static READ: RefCell<Option<Box<dyn Fn() -> bool>>> = const { RefCell::new(None) };
}
/// Wakes the UI thread when the desktop has said something; everything else happens there.
fn watch(connection: &Connection) {
    let (done, answer) = mpsc::channel();
    loop {
        let fd = connection.as_fd();
        let mut wait = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; the connection keeps its socket open.
        if unsafe { libc::poll(&mut wait, 1, -1) } < 0 {
            continue;
        }
        let done = done.clone();
        let asked = slint::invoke_from_event_loop(move || {
            let alive = READ.with(|r| r.borrow().as_ref().is_some_and(|read| read()));
            let _ = done.send(alive);
        });
        if asked.is_err() || answer.recv() != Ok(true) {
            return;
        }
    }
}

impl Wayland {
    fn read(&self) -> bool {
        let events = {
            let (mut queue, mut state) = (self.queue.borrow_mut(), self.state.borrow_mut());
            if let Some(guard) = queue.prepare_read() {
                match guard.read() {
                    Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    }
                    Err(e) => {
                        log::warn!("[Overlay] the desktop hung up: {e}");
                        return false;
                    }
                    Ok(_) => {}
                }
            }
            if let Err(e) = queue.dispatch_pending(&mut state) {
                log::warn!("[Overlay] {e}");
                return false;
            }
            std::mem::take(&mut state.events)
        };
        deliver(events);
        self.flush();
        true
    }
    fn flush(&self) {
        let _ = self.connection.flush();
    }
    fn picture(&self, id: usize, size: (u32, u32)) -> Option<Picture> {
        let length = size.0 as usize * size.1 as usize * 4;
        // SAFETY: a new anonymous file of `length` bytes, mapped once; both are checked.
        let (file, memory) = unsafe {
            let fd = libc::memfd_create(c"lag-overlay".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return None;
            }
            let file = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(fd, length as i64) != 0 {
                return None;
            }
            let access = libc::PROT_READ | libc::PROT_WRITE;
            let memory = libc::mmap(std::ptr::null_mut(), length, access, libc::MAP_SHARED, fd, 0);
            (file, (memory != libc::MAP_FAILED).then(|| NonNull::new(memory.cast())).flatten()?)
        };
        let pool = self.shm.create_pool(file.as_fd(), length as i32, &self.handle, ());
        let (w, h) = (size.0 as i32, size.1 as i32);
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &self.handle, id);
        pool.destroy();
        Some(Picture { buffer, memory, length, size, busy: false })
    }
}
impl Desktop for Wayland {
    fn screen(&self) -> (u32, u32, f32) {
        let output = self.state.borrow().outputs.first().map(|o| o.2);
        let output = output.unwrap_or(Output { size: (1920, 1080), ..Output::default() });
        (output.pixels().0, output.pixels().1, output.scale())
    }
    fn show(&self, id: usize, layout: &Layout) {
        let mut state = self.state.borrow_mut();
        let shown = state.shown.entry(id).or_insert_with(|| {
            let surface = self.compositor.create_surface(&self.handle, id);
            // no screen named: the desktop takes the one in use
            let layer = self.layers.get_layer_surface(&surface, None, Layer::Overlay, "lag".into(), &self.handle, id);
            let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&surface, &self.handle, ()));
            Shown { surface, layer, viewport, pictures: Vec::new() }
        });
        let logical = |v: i32| (v as f32 / layout.scale).round() as i32;
        let size = |v: u32| (v as f32 / layout.scale).ceil().max(1.0) as u32;
        let layer = &shown.layer;
        match layout.place {
            Place::Corner(inset) => {
                layer.set_anchor(Anchor::Top | Anchor::Right);
                layer.set_margin(logical(inset), logical(inset), 0, 0);
                layer.set_exclusive_zone(0);
                layer.set_size(size(layout.size.0), size(layout.size.1));
            }
            Place::At(x, y) => {
                layer.set_anchor(Anchor::Top | Anchor::Left);
                layer.set_margin(logical(y), 0, 0, logical(x));
                layer.set_exclusive_zone(-1);
                layer.set_size(size(layout.size.0), size(layout.size.1));
            }
            Place::Cover => {
                layer.set_anchor(Anchor::all());
                layer.set_margin(0, 0, 0, 0);
                layer.set_exclusive_zone(-1);
                layer.set_size(0, 0);
            }
        }
        layer.set_keyboard_interactivity(if layout.keyboard {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        });
        if layout.click_through {
            let nothing = self.compositor.create_region(&self.handle, ());
            shown.surface.set_input_region(Some(&nothing));
            nothing.destroy();
        } else {
            shown.surface.set_input_region(None);
        }
        // the first commit has no picture: the desktop answers with `Configure`
        shown.surface.commit();
        drop(state);
        self.flush();
    }
    fn hide(&self, id: usize) {
        let mut guard = self.state.borrow_mut();
        let state = &mut *guard;
        state.shown.remove(&id);
        for held in [&mut state.under, &mut state.typing] {
            if *held == Some(id) {
                *held = None;
            }
        }
        drop(guard);
        self.flush();
    }
    fn present(
        &self,
        id: usize,
        pixels: &[PremultipliedRgbaColor],
        size: (u32, u32),
        changed: &PhysicalRegion,
    ) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(shown) = state.shown.get_mut(&id) else { return false };
        shown.pictures.retain(|p| p.busy || p.size == size);
        let free = match shown.pictures.iter().position(|p| !p.busy) {
            Some(free) => free,
            None if shown.pictures.len() >= PICTURES => return false,
            None => {
                let Some(picture) = self.picture(id, size) else { return false };
                shown.pictures.push(picture);
                shown.pictures.len() - 1
            }
        };
        let picture = &mut shown.pictures[free];
        // SAFETY: mapped with this length; the desktop does not read a picture that is not busy.
        copy(pixels, unsafe { std::slice::from_raw_parts_mut(picture.memory.as_ptr(), picture.length) });
        picture.busy = true;
        shown.surface.attach(Some(&picture.buffer), 0, 0);
        for (at, part) in changed.iter() {
            shown.surface.damage_buffer(at.x, at.y, part.width as i32, part.height as i32);
        }
        shown.surface.frame(&self.handle, id);
        shown.surface.commit();
        drop(state);
        self.flush();
        true
    }
    /// The layout asked for it already.
    fn take_keyboard(&self, _id: usize) -> bool {
        true
    }
}

impl State {
    fn add_output(&mut self, registry: &wl_registry::WlRegistry, name: u32, version: u32, handle: &QueueHandle<Self>) {
        let output: wl_output::WlOutput = registry.bind(name, version.min(4), handle, name);
        if let Some(manager) = &self.xdg_output {
            manager.get_xdg_output(&output, handle, name);
        }
        self.outputs.push((name, output, Output::default()));
    }
    fn output(&mut self, name: u32) -> Option<&mut Output> {
        self.outputs.iter_mut().find(|o| o.0 == name).map(|o| &mut o.2)
    }
    fn tell(&mut self, id: Option<usize>, event: Event) {
        self.events.extend(id.map(|id| (id, event)));
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => {
                state.add_output(registry, name, version, handle);
            }
            wl_registry::Event::GlobalRemove { name } => state.outputs.retain(|o| o.0 != name),
            _ => {}
        }
    }
}
impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.output(*name) else { return };
        match event {
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. }
                if flags.contains(wl_output::Mode::Current) =>
            {
                output.size = (width, height);
            }
            wl_output::Event::Geometry { transform: WEnum::Value(turn), .. } => {
                // the odd ones are turned by a quarter
                output.turned = u32::from(turn) % 2 == 1;
            }
            wl_output::Event::Scale { factor } => output.whole = factor,
            _ => {}
        }
    }
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (zxdg_output_v1::Event::LogicalSize { width, height }, Some(output)) = (event, state.output(*name)) {
            output.logical = (width, height);
        }
    }
}
impl Dispatch<wl_surface::WlSurface, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::Enter { output } = event {
            let scale = state.outputs.iter().find(|o| o.1 == output).map(|o| o.2.scale());
            state.events.extend(scale.map(|scale| (*id, Event::Scale(scale))));
        }
    }
}
impl Dispatch<ZwlrLayerSurfaceV1, usize> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                if let Some(viewport) = state.shown.get(id).and_then(|s| s.viewport.as_ref()) {
                    viewport.set_destination(width.max(1) as i32, height.max(1) as i32);
                }
                state.events.push((*id, Event::Ready((width > 0 && height > 0).then_some((width, height)))));
            }
            zwlr_layer_surface_v1::Event::Closed => state.events.push((*id, Event::Closed)),
            _ => {}
        }
    }
}
impl Dispatch<WlCallback, usize> for State {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        _: wayland_client::protocol::wl_callback::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.events.push((*id, Event::Frame));
    }
}
impl Dispatch<WlBuffer, usize> for State {
    fn event(
        state: &mut Self,
        buffer: &WlBuffer,
        _: wayland_client::protocol::wl_buffer::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let pictures = state.shown.get_mut(id).map(|s| &mut s.pictures);
        if let Some(picture) = pictures.and_then(|p| p.iter_mut().find(|p| p.buffer == *buffer)) {
            picture.busy = false;
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(has) } = event else { return };
        if has.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
            let pointer = seat.get_pointer(handle, ());
            state.cursor = state.cursors.as_ref().map(|c| c.get_pointer(&pointer, handle, ()));
            state.pointer = Some(pointer);
        }
        if has.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
            state.keyboard = Some(seat.get_keyboard(handle, ()));
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                state.under = surface.data::<usize>().copied();
                if let Some(cursor) = &state.cursor {
                    cursor.set_shape(serial, Shape::Default);
                }
                state.tell(state.under, Event::Pointer(Some((surface_x as f32, surface_y as f32))));
            }
            wl_pointer::Event::Leave { .. } => {
                let left = state.under.take();
                state.tell(left, Event::Pointer(None));
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.tell(state.under, Event::Pointer(Some((surface_x as f32, surface_y as f32))));
            }
            wl_pointer::Event::Button { button, state: WEnum::Value(pressed), .. } => {
                let button = match button {
                    0x110 => PointerEventButton::Left,
                    0x111 => PointerEventButton::Right,
                    0x112 => PointerEventButton::Middle,
                    _ => return,
                };
                state.tell(state.under, Event::Button(button, pressed == wl_pointer::ButtonState::Pressed));
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(axis), value, .. } => {
                // a notch is 15 units here and 60 pixels in the rest of Lag
                let by = -value as f32 * 4.0;
                let vertical = axis == wl_pointer::Axis::VerticalScroll;
                state.tell(state.under, if vertical { Event::Scroll(0.0, by) } else { Event::Scroll(by, 0.0) });
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                state.typing = surface.data::<usize>().copied();
                state.tell(state.typing, Event::Focus(true));
            }
            wl_keyboard::Event::Leave { .. } => {
                let left = state.typing.take();
                state.tell(left, Event::Focus(false));
            }
            wl_keyboard::Event::Key { key: code, state: WEnum::Value(pressed), .. } => {
                if let Some(text) = key(code) {
                    state.tell(state.typing, Event::Key(text, pressed == wl_keyboard::KeyState::Pressed));
                }
            }
            _ => {}
        }
    }
}
delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlRegion);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);
delegate_noop!(State: ZxdgOutputManagerV1);
delegate_noop!(State: WpCursorShapeManagerV1);
delegate_noop!(State: WpCursorShapeDeviceV1);

#[cfg(test)]
mod tests {
    use super::Output;

    #[test]
    fn scales_come_from_the_two_sizes_of_a_screen() {
        let screen = |size, logical, turned, whole| Output { size, logical, turned, whole };
        assert_eq!(screen((3440, 1440), (2752, 1152), false, 2).scale(), 1.25);
        assert_eq!(screen((1920, 1080), (720, 1280), true, 1).scale(), 1.5);
        assert_eq!(screen((1920, 1080), (720, 1280), true, 1).pixels(), (1080, 1920));
        assert_eq!(screen((1920, 1080), (0, 0), false, 2).scale(), 2.0);
        assert_eq!(Output::default().scale(), 1.0);
    }
}
