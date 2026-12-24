//! Every top-level window of the desktop.
#[path = "windows/window.rs"]
mod window;

use super::{catalog, gpu_history::GpuHistory, library::GameLibrary, Facts};
use crate::overlay::gpu_usage::GpuUsageProbe;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow};

#[derive(Default)]
pub(super) struct Scanner {
    probe: GpuUsageProbe,
    gpu: GpuHistory,
}
impl Scanner {
    /// Nothing is remembered about the windows themselves.
    pub(super) fn forget(&mut self) {}
    pub(super) fn scan(&mut self, monitor_device_id: Option<&str>, _: &GameLibrary) -> Vec<Facts> {
        self.probe.sample();
        self.gpu.push(self.probe.loads());
        let foreground = unsafe { GetForegroundWindow().0 as isize };
        enumerate_windows()
            .into_iter()
            .filter_map(|hwnd| window::WindowFacts::read(hwnd, monitor_device_id, foreground))
            .map(|w| Facts {
                hwnd: w.hwnd,
                pid: w.pid,
                path: w.path,
                exe: w.exe,
                title: w.title,
                launched: false,
                engine_window: catalog::is_engine_class(&w.class),
                fullscreen: w.fullscreen,
                focused: w.focused,
                sustained_gpu: self.gpu.sustained(w.pid),
            })
            .collect()
    }
}

pub(super) struct Program {
    pub path: String,
    pub exe: String,
    pub launched: bool,
}
pub(super) fn program(pid: u32) -> Option<Program> {
    let path = window::process_path(pid)?;
    let exe = path.rsplit(['\\', '/']).next().unwrap_or("").to_owned();
    Some(Program { path, exe, launched: false })
}

/// Every top-level window, in Z order.
fn enumerate_windows() -> Vec<isize> {
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        // EnumWindows is synchronous: the Vec outlives every callback.
        let list = unsafe { &mut *(param.0 as *mut Vec<isize>) };
        list.push(hwnd.0 as isize);
        BOOL(1)
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut list as *mut _ as isize));
    }
    list
}
