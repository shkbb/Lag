//! The monitors as the desktop has them: names, places, sizes, refresh rates. The kernel (lag-core) only knows what is
//! plugged in; `lag_core::hardware` asks here once `install` was called.
use lag_core::hardware::MonitorInfo;
use std::collections::HashMap;
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_output::{self, Transform, WlOutput},
        wl_registry,
    },
    Connection, Dispatch, QueueHandle, WEnum,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};

type Failure = Box<dyn std::error::Error>;

pub fn install() {
    lag_core::hardware::ask_desktop(monitors);
}
/// Empty: the desktop does not say.
pub fn monitors() -> Vec<MonitorInfo> {
    let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let found = if on_wayland { wayland() } else { super::x11::monitors() };
    let mut found = found.unwrap_or_else(|e| {
        log::debug!("[HardwareDetector] the desktop does not name its monitors: {e}");
        Vec::new()
    });
    found.retain(|m| m.width > 0 && m.height > 0);
    // from left to right, as people count them
    found.sort_by_key(|m| (m.x, m.y));
    if !found.iter().any(|m| m.is_primary) {
        // Wayland has no main one: the one at the corner everything is counted from
        let main = found.iter().position(|m| (m.x, m.y) == (0, 0)).unwrap_or(0);
        found.iter_mut().skip(main).take(1).for_each(|m| m.is_primary = true);
    }
    for (i, m) in found.iter_mut().enumerate() {
        m.index = i as i32;
    }
    found
}

#[derive(Default)]
struct Output {
    monitor: MonitorInfo,
    turned: bool,
}
#[derive(Default)]
struct Desk(HashMap<u32, Output>);
fn wayland() -> Result<Vec<MonitorInfo>, Failure> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Desk>(&connection)?;
    let handle = queue.handle();
    let mut desk = Desk::default();
    let outputs = globals.contents().with_list(|all| {
        let outputs = all.iter().filter(|g| g.interface == "wl_output");
        outputs.map(|g| (g.name, g.version)).collect::<Vec<_>>()
    });
    // what stands where in the desktop's own units: without it (it is everywhere) the plain places are taken
    let describer = globals.bind::<ZxdgOutputManagerV1, _, _>(&handle, 1..=3, ()).ok();
    for (id, version) in outputs {
        desk.0.insert(id, Output::default());
        let output: WlOutput = globals.registry().bind(id, version.min(4), &handle, id);
        if let Some(describer) = &describer {
            describer.get_xdg_output(&output, &handle, id);
        }
    }
    queue.roundtrip(&mut desk)?;
    let turned = |mut o: Output| {
        if o.turned {
            (o.monitor.width, o.monitor.height) = (o.monitor.height, o.monitor.width);
        }
        o.monitor
    };
    Ok(desk.0.into_values().map(turned).collect())
}
impl Dispatch<WlOutput, u32> for Desk {
    fn event(desk: &mut Self, _: &WlOutput, event: wl_output::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(Output { monitor, turned }) = desk.0.get_mut(id) else { return };
        match event {
            wl_output::Event::Geometry { x, y, transform, .. } => {
                // the description below, when there is one, comes after this and is the exact one
                (monitor.x, monitor.y) = (x, y);
                let sideways = [Transform::_90, Transform::_270, Transform::Flipped90, Transform::Flipped270];
                *turned = matches!(transform, WEnum::Value(t) if sideways.contains(&t));
            }
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, refresh }
                if flags.contains(wl_output::Mode::Current) =>
            {
                (monitor.width, monitor.height) = (width.max(0) as u32, height.max(0) as u32);
                monitor.refresh_rate = (refresh.max(0) as u32 + 500) / 1000;
            }
            wl_output::Event::Name { name } => monitor.device_name = name,
            _ => {}
        }
    }
}
impl Dispatch<ZxdgOutputV1, u32> for Desk {
    fn event(
        desk: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(Output { monitor, .. }) = desk.0.get_mut(id) else { return };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (monitor.x, monitor.y) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                monitor.on_desk = (width.max(0) as u32, height.max(0) as u32);
            }
            zxdg_output_v1::Event::Name { name } => monitor.device_name = name,
            _ => {}
        }
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Desk {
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
delegate_noop!(Desk: ignore ZxdgOutputManagerV1);

#[cfg(test)]
mod tests {
    /// `--ignored --nocapture`: what this desktop says.
    #[test]
    #[ignore]
    fn live_monitors() {
        super::install();
        for m in lag_core::hardware::get_available_monitors() {
            println!("{m:?}\n{}", m.label());
        }
    }
}
