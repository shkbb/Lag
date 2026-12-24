//! The icon in the desktop's panel (StatusNotifierItem: KDE, Xfce, Sway's bar, GNOME with the AppIndicator extension).
//! The panel draws the menu itself. A panel that starts later finds the icon too.
use super::{themed_icon_rgba, Event, IconStyle, Item};
use crate::TrayMenuWindow;
use ksni::{
    blocking::{Handle, TrayMethods},
    menu::{MenuItem, StandardItem},
};
use std::cell::RefCell;

struct Sni {
    style: IconStyle,
    items: Vec<Item>,
    send: Box<dyn Fn(Event) + Send + Sync>,
}
impl ksni::Tray for Sni {
    fn id(&self) -> String {
        crate::system::APP_ID.into()
    }
    fn title(&self) -> String {
        "Lag".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48].into_iter().filter_map(|size| picture(self.style, size)).collect()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.send)(Event::Open);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.items
            .iter()
            .map(|item| {
                let action = item.action;
                StandardItem {
                    // an underscore would mark a key to press
                    label: item.label.replace('_', "__"),
                    enabled: item.enabled,
                    activate: Box::new(move |it: &mut Self| (it.send)(Event::Act(action))),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }
}

pub(super) struct Icon {
    handle: Handle<Sni>,
    items: RefCell<Vec<Item>>,
}
impl Icon {
    pub(super) fn new(
        style: IconStyle,
        send: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let sni = Sni { style, items: Vec::new(), send: Box::new(send) };
        Ok(Self {
            handle: {
                // a sandbox may not take a name on the bus
                let sni = sni.disable_dbus_name(crate::system::sandboxed());
                sni.assume_sni_available(true).spawn()?
            },
            items: RefCell::default(),
        })
    }
    pub(super) fn set_style(&self, style: IconStyle) -> bool {
        self.handle.update(|it| it.style = style).is_some()
    }
    pub(super) fn set_items(&self, items: Vec<Item>) {
        if *self.items.borrow() != items {
            self.items.replace(items.clone());
            self.handle.update(|it| it.items = items);
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        self.handle.shutdown().wait();
    }
}
fn picture(style: IconStyle, size: u32) -> Option<ksni::Icon> {
    let (mut data, width, height) = themed_icon_rgba(style, size)?;
    for pixel in data.as_chunks_mut::<4>().0 {
        // RGBA to ARGB
        pixel.rotate_right(1);
    }
    Some(ksni::Icon { width: width as i32, height: height as i32, data })
}
/// The panel shows the menu itself.
pub(super) fn show_menu_at(_menu: &TrayMenuWindow, _x: i32, _y: i32) {}
