//! The icon in Windows' notification area; its menu is our own window.
use super::{themed_icon_rgba, Event, IconStyle, Item};
use crate::{ComponentHandle, TrayMenuWindow};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub(super) struct Icon(TrayIcon);
impl Icon {
    pub(super) fn new(
        style: IconStyle,
        send: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let icon = picture(style).or_else(|| picture(IconStyle::Dark)).ok_or("no tray icon")?;
        let icon = TrayIconBuilder::new().with_tooltip("Lag").with_icon(icon).build()?;
        TrayIconEvent::set_event_handler(Some(move |event| {
            let TrayIconEvent::Click { button, button_state: MouseButtonState::Up, position, .. } = event else {
                return;
            };
            match button {
                MouseButton::Left => send(Event::Open),
                MouseButton::Right => send(Event::Menu(position.x as i32, position.y as i32)),
                _ => {}
            }
        }));
        Ok(Self(icon))
    }
    pub(super) fn set_style(&self, style: IconStyle) -> bool {
        let Some(icon) = picture(style) else { return false };
        let _ = self.0.set_icon(Some(icon));
        true
    }
    /// The menu is our own window (ui/tray_menu.slint).
    pub(super) fn set_items(&self, _items: Vec<Item>) {}
}
impl Drop for Icon {
    fn drop(&mut self) {
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}
fn picture(style: IconStyle) -> Option<tray_icon::Icon> {
    let (rgba, w, h) = themed_icon_rgba(style, 32)?;
    tray_icon::Icon::from_rgba(rgba, w, h).ok()
}

/// Opens the menu with its bottom-right corner at the cursor (above the taskbar), kept inside the work area,
/// and gives it focus so a click anywhere else closes it.
pub(super) fn show_menu_at(menu: &TrayMenuWindow, x: i32, y: i32) {
    // shown first so its size is known; repositioned in the same turn, before the first frame is presented
    let _ = menu.show();
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        let size = menu.window().size();
        let logical = size.to_logical(menu.window().scale_factor());
        let w = (logical.width * scale) as i32;
        let h = (logical.height * scale) as i32;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut px, mut py) = (x - w, y - h);
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            let r = info.rcWork;
            px = px.clamp(r.left, (r.right - w).max(r.left));
            py = py.clamp(r.top, (r.bottom - h).max(r.top));
        }
        menu.window().set_position(slint::PhysicalPosition::new(px, py));
    }
    if let Some(hwnd) = crate::shell::nofocus::hwnd(menu.window()) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
        }
    }
}
