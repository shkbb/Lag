//! Tells the desktop's questions (which screen to record, the hotkeys, a file) which window they belong to: without
//! it they open behind Lag.
use crate::{ui_twin::rt::TwinComponent, AppWindow};
use lag_capture::linux::portal::set_parent;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use slint::winit_030::winit::event::WindowEvent;
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
};
use wayland_client::{
    backend::{Backend, ObjectId},
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_surface::WlSurface},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2::{self, ZxdgExportedV2},
    zxdg_exporter_v2::ZxdgExporterV2,
};

type Failure = Box<dyn std::error::Error>;
/// The window that is known to the desktop; its name works as long as this lives.
struct Known {
    exported: ZxdgExportedV2,
    connection: Connection,
}
impl Drop for Known {
    fn drop(&mut self) {
        self.exported.destroy();
        let _ = self.connection.flush();
    }
}
thread_local! {
    static KNOWN: RefCell<Option<Known>> = const { RefCell::new(None) };
    /// The window that was told about already.
    static TOLD: Cell<usize> = const { Cell::new(0) };
}

/// The main window's events: the desktop knows it from the first picture on. (Not from the first key: a window that
/// opens behind another program has no keyboard, and a recording must not wait for it.)
pub fn on_event(ui: &AppWindow, event: &WindowEvent) {
    match event {
        WindowEvent::RedrawRequested | WindowEvent::Focused(true) => {}
        WindowEvent::Destroyed => return TOLD.set(0),
        _ => return,
    }
    let handle = ui.window().window_handle();
    let window = handle.window_handle().map(|w| w.as_raw());
    let id = match window {
        Ok(RawWindowHandle::Wayland(w)) => w.surface.as_ptr() as usize,
        Ok(RawWindowHandle::Xlib(w)) => w.window as usize,
        Ok(RawWindowHandle::Xcb(w)) => w.window.get() as usize,
        _ => return,
    };
    if TOLD.replace(id) == id {
        return;
    }
    match (window, handle.display_handle().map(|d| d.as_raw())) {
        (Ok(RawWindowHandle::Wayland(w)), Ok(RawDisplayHandle::Wayland(d))) => {
            // SAFETY: both belong to the main window, which is alive during its own event.
            match unsafe { export(d.display.as_ptr(), w.surface.as_ptr()) } {
                Ok((known, name)) => {
                    KNOWN.set(Some(known));
                    set_parent(format!("wayland:{name}"));
                }
                Err(e) => log::info!("[System] the desktop's questions may open behind Lag: {e}"),
            }
        }
        _ => set_parent(format!("x11:{id:x}")),
    }
}
/// # Safety
/// The Wayland connection of the main window and its surface, both alive.
unsafe fn export(display: *mut c_void, surface: *mut c_void) -> Result<(Known, String), Failure> {
    // SAFETY: the caller's promise; the connection is only borrowed.
    let connection = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
    let (globals, mut queue) = registry_queue_init::<Name>(&connection)?;
    let exporter: ZxdgExporterV2 = globals.bind(&queue.handle(), 1..=1, ())?;
    // SAFETY: the caller's promise.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }?;
    let exported = exporter.export_toplevel(&WlSurface::from_id(&connection, id)?, &queue.handle(), ());
    exporter.destroy();
    let known = Known { exported, connection };
    let mut name = Name(None);
    queue.roundtrip(&mut name)?;
    Ok((known, name.0.ok_or("no name given")?))
}

struct Name(Option<String>);
impl Dispatch<ZxdgExportedV2, ()> for Name {
    fn event(
        name: &mut Self,
        _: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            name.0 = Some(handle);
        }
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Name {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Name: ZxdgExporterV2);
