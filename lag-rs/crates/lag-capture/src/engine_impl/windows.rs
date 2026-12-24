//! Windows: windows and monitors are captured one by one (Windows Graphics Capture), Win32 tells about both.
use super::lock;
use crate::d3d::D3D11Context;
use crate::engine::EngineOptions;
use crate::overlay::{OverlayCompositor, OverlayOptions};
pub(super) use crate::perf_guard::apply_once as prepare;
use crate::shade::Light;
use crate::wgc::WgcCapture;
pub(super) use crate::wgc::{CaptureTarget, FrameCallback};
use crate::Frame;
use lag_core::hardware::{get_available_monitors, screens_of, MonitorInfo};
use lag_core::screens::{arrange, Choice, Picture};
use std::sync::Mutex;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, STILL_ACTIVE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, SetPriorityClass,
    HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsWindow};

/// One window or monitor, or all the monitors of a layout.
pub(super) struct Capture(Vec<WgcCapture>);
impl Capture {
    pub(super) fn stop(&mut self) {
        self.0.iter_mut().for_each(WgcCapture::stop);
    }
}
pub(super) const CAPTURE_NAME: &str = "WGC";

pub(crate) fn is_supported() -> bool {
    WgcCapture::is_supported()
}
/// The card the screen hangs on captures: the desktop's pictures are there already. The chosen card (-1: that same one)
/// encodes.
pub(super) fn device(adapter_index: i32, monitor: Option<&str>) -> Result<D3D11Context, String> {
    let open = |index| D3D11Context::new(index).map_err(|e| e.message());
    let screen = resolve_monitor(monitor).or_else(|| resolve_monitor(None)).and_then(|m| card_of(m.0));
    match screen {
        Some(screen) if adapter_index >= 0 && adapter_index != screen => {
            let (screen, chosen) = (open(screen)?, open(adapter_index)?);
            // a card that is gone was replaced by the default one, which may be the screen's
            Ok(if screen.is_same_card(&chosen) { screen } else { screen.with_coder(chosen) })
        }
        Some(screen) => open(screen),
        None => open(adapter_index),
    }
}
/// DXGI's number of the card a monitor (HMONITOR) hangs on.
pub(crate) fn card_of(monitor: isize) -> Option<i32> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: enumeration only.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for i in 0.. {
            let card = factory.EnumAdapters1(i).ok()?;
            for j in 0.. {
                let Ok(output) = card.EnumOutputs(j) else { break };
                if output.GetDesc().is_ok_and(|d| d.Monitor.0 as isize == monitor) {
                    return Some(i as i32);
                }
            }
        }
    }
    None
}
pub(super) fn set_high_priority(on: bool) {
    let class = if on { HIGH_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), class);
    }
}

/// The monitors of this PC and the picture they make.
struct Desk {
    monitors: Vec<MonitorInfo>,
    layout: Picture,
}
fn desk(choice: &Choice) -> Option<Desk> {
    let monitors = get_available_monitors();
    let layout = arrange(&screens_of(&monitors), choice)?;
    Some(Desk { monitors, layout })
}

/// Every window and monitor may be captured at any time: nothing to ask for and nothing to keep.
pub(super) struct Desktop {
    /// The monitors that are recorded together. When they change, the picture has to be laid out anew.
    together: Mutex<Option<Vec<MonitorInfo>>>,
    /// What is recorded, and whether its screen was in HDR mode.
    begun: Mutex<Vec<(CaptureTarget, bool)>>,
}
impl Desktop {
    pub(super) fn new() -> Self {
        Self { together: Mutex::new(None), begun: Mutex::default() }
    }
    pub(super) fn start(&self) {}
    pub(super) fn release(&self) {
        *lock(&self.together) = None;
        lock(&self.begun).clear();
    }
    pub(super) fn access(&self) -> crate::engine::Access {
        crate::engine::Access::Given
    }
    /// A monitor was plugged in, taken away or moved while several are recorded, or HDR was switched on or off.
    pub(super) fn is_lost(&self) -> bool {
        let mut begun = lock(&self.begun);
        if begun.iter().any(|&(target, hdr)| is_there(target) && screen_of(target).is_some() != hdr) {
            log::info!("[hdr] switched on or off: the recording goes on in the other light.");
            begun.clear();
            return true;
        }
        drop(begun);
        let mut together = lock(&self.together);
        let lost = together.as_ref().is_some_and(|t| *t != get_available_monitors());
        if lost {
            *together = None;
        }
        lost
    }
    /// HMONITOR, size and name of the monitor to record; of several, the size of the whole picture.
    pub(super) fn monitor(
        &self,
        device: Option<&str>,
        _: &D3D11Context,
        opts: &EngineOptions,
        _: &dyn Fn() -> bool,
    ) -> Option<(isize, i32, i32, String)> {
        let found = resolve_monitor(device).filter(|m| m.1 >= 2 && m.2 >= 2);
        if let Some(desk) = opts.screens.as_ref().and_then(desk) {
            let name = format!("{} screens", desk.layout.parts.len());
            let main = found.or_else(|| resolve_monitor(None)).map_or(0, |m| m.0);
            return Some((main, desk.layout.width as i32, desk.layout.height as i32, name));
        }
        if found.is_none() {
            log::info!("[VfrReplayEngine] no monitor to capture (id='{}').", device.unwrap_or(""));
        }
        found
    }
    pub(super) fn window_size(
        &self,
        hwnd: isize,
        _: &D3D11Context,
        opts: &EngineOptions,
        _: &dyn Fn() -> bool,
    ) -> Option<(i32, i32)> {
        if let Some(desk) = opts.screens.as_ref().and_then(desk) {
            return Some((desk.layout.width as i32, desk.layout.height as i32));
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut r) }.ok()?;
        Some((r.right - r.left, r.bottom - r.top))
    }
    /// The screen in HDR mode that is going to be recorded; of several, the first one.
    pub(super) fn light(&self, target: CaptureTarget, opts: &EngineOptions) -> Option<crate::hdr::Screen> {
        crate::hdr::forget();
        if let Some(Desk { monitors, layout }) = opts.screens.as_ref().and_then(desk) {
            let handles = layout.parts.iter().filter_map(|p| resolve_monitor(Some(&monitors[p.screen].device_name)));
            return handles.into_iter().find_map(|m| crate::hdr::screen(m.0));
        }
        screen_of(target)
    }
    pub(super) fn capture(
        &self,
        target: CaptureTarget,
        d3d: &D3D11Context,
        opts: &EngineOptions,
        on_frame: FrameCallback,
    ) -> Result<Capture, String> {
        if let Some(Desk { monitors, layout }) = opts.screens.as_ref().and_then(desk) {
            let handle = |i: usize| resolve_monitor(Some(&monitors[i].device_name)).map(|m| m.0);
            let handles: Option<Vec<isize>> = layout.parts.iter().map(|p| handle(p.screen)).collect();
            let handles = handles.ok_or("a monitor went away")?;
            let (cursor, fps) = (opts.capture_cursor, opts.max_fps);
            let first = handles.iter().find_map(|&m| crate::hdr::screen(m)).filter(|_| opts.hdr);
            let light = first.map_or(Light::Sdr, |s| Light::Hdr { white: s.white });
            let started = crate::several::start(d3d, &layout, &handles, light, cursor, fps, on_frame);
            let captures = started.map_err(|e| e.message())?;
            log::info!("[several] {} screens in {}x{}.", captures.len(), layout.width, layout.height);
            *lock(&self.together) = Some(monitors);
            let one = |&m: &isize| (CaptureTarget::Monitor(m), crate::hdr::screen(m).is_some());
            *lock(&self.begun) = handles.iter().map(one).collect();
            return Ok(Capture(captures));
        }
        let hdr = screen_of(target).is_some();
        let mut capture = WgcCapture::new(target, hdr);
        *lock(&self.begun) = vec![(target, hdr)];
        let started = capture.start(d3d, opts.capture_cursor, opts.max_fps, on_frame, Box::new(|| {}));
        started.map(|()| Capture(vec![capture])).map_err(|e| e.message())
    }
}

/// The HDR screen something is on.
fn screen_of(target: CaptureTarget) -> Option<crate::hdr::Screen> {
    crate::hdr::screen(match target {
        CaptureTarget::Monitor(m) => m,
        CaptureTarget::Window(w) => monitor_of_window(w),
    })
}
fn is_there(target: CaptureTarget) -> bool {
    match target {
        CaptureTarget::Monitor(_) => true,
        CaptureTarget::Window(w) => is_window(w),
    }
}

/// The compositor holds D2D/DirectWrite COM objects. They are only ever touched under the engine's `overlay` mutex
/// (one frame at a time), which is the serialised access D2D allows; the D3D device is multithread-protected.
pub(super) struct Overlay(OverlayCompositor);
// SAFETY: see the type docs: access is serialised by `Shared::overlay`.
unsafe impl Send for Overlay {}
impl Overlay {
    pub(super) fn new(d3d: &D3D11Context, options: OverlayOptions) -> Result<Self, String> {
        OverlayCompositor::new(d3d, options).map(Self).map_err(|e| e.message())
    }
    pub(super) fn compose(&mut self, frame: &Frame, white: f32) -> Result<Option<Frame>, String> {
        self.0.compose(frame, white).map_err(|e| e.message())
    }
}

pub(super) fn monitor_of_window(hwnd: isize) -> isize {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) }.0 as isize
}

pub(super) fn foreground() -> Option<isize> {
    Some(unsafe { GetForegroundWindow() }.0 as isize)
}

static FOCUS_SINK: Mutex<Option<std::sync::mpsc::Sender<isize>>> = Mutex::new(None);

unsafe extern "system" fn on_win_event(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Hook callback: only enqueue (never block the system's event delivery).
    if let Some(tx) = lock(&FOCUS_SINK).as_ref() {
        let _ = tx.send(hwnd.0 as isize);
    }
}

/// Tells `on_change` the foreground window whenever it changes, until it returns false: a message-loop thread with an
/// out-of-context WinEvent hook, plus a worker that calls `on_change`.
pub(super) fn watch_foreground(on_change: impl Fn(isize) -> bool + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel::<isize>();
    *lock(&FOCUS_SINK) = Some(tx);
    let _ = std::thread::Builder::new().name("LagFocusHook".into()).spawn(|| unsafe {
        use windows::Win32::UI::Accessibility::SetWinEventHook;
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, TranslateMessage, EVENT_SYSTEM_FOREGROUND, MSG, WINEVENT_OUTOFCONTEXT,
            WINEVENT_SKIPOWNPROCESS,
        };
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        if hook.is_invalid() {
            log::info!("[VfrReplayEngine] foreground hook unavailable \u{2014} follow-screen mode disabled.");
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let _ = std::thread::Builder::new().name("LagFocusWorker".into()).spawn(move || {
        while let Ok(mut fg) = rx.recv() {
            // Alt+Tab fires a burst of foreground changes; act on the latest one.
            while let Ok(next) = rx.try_recv() {
                fg = next;
            }
            if !on_change(fg) {
                return;
            }
        }
    });
}

pub(super) fn is_window(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut _))) }.as_bool()
}

pub(super) fn window_pid(hwnd: isize) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
    pid
}

pub(super) fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        ok
    }
}

/// `<ProcessName>.exe` like C# `Process.ProcessName + ".exe"`.
pub(super) fn process_exe_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let file = full.rsplit(['\\', '/']).next()?.to_string();
        let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(&file);
        Some(format!("{stem}.exe"))
    }
}

/// HMONITOR + size + device name for `device` (`\\.\DISPLAYn`), or the primary monitor when None/empty.
fn resolve_monitor(device: Option<&str>) -> Option<(isize, i32, i32, String)> {
    struct Ctx<'a> {
        want: Option<&'a str>,
        found: Option<(isize, i32, i32, String)>,
    }
    unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(data.0 as *mut Ctx) };
        if ctx.found.is_some() {
            return true.into();
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(h, &mut info.monitorInfo as *mut _ as *mut _) }.as_bool() {
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..len]);
            let primary = info.monitorInfo.dwFlags & 1 != 0;
            let matched = match ctx.want {
                None | Some("") => primary,
                Some(w) => name.eq_ignore_ascii_case(w),
            };
            if matched {
                let m = info.monitorInfo.rcMonitor;
                ctx.found = Some((h.0 as isize, m.right - m.left, m.bottom - m.top, name));
            }
        }
        true.into()
    }
    let mut ctx = Ctx { want: device, found: None };
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_screens_card_captures_and_the_chosen_one_encodes() {
        let (monitor, ..) = resolve_monitor(None).expect("primary monitor");
        let screen = card_of(monitor).expect("its card");
        let own = device(-1, None).unwrap();
        assert!(std::ptr::eq(own.coder(), &own));
        assert!(own.is_same_card(&D3D11Context::new(screen).unwrap()));
        assert!(device(screen, None).unwrap().coder().is_same_card(&own));
        for other in (0..4).filter(|i| *i != screen) {
            let Ok(card) = D3D11Context::new(other) else { continue };
            let both = device(other, None).unwrap();
            assert!(both.is_same_card(&own));
            assert!(both.coder().is_same_card(&card));
        }
    }
    #[test]
    fn primary_monitor_resolves() {
        let (h, w, hgt, name) = resolve_monitor(None).expect("primary monitor");
        assert!(h != 0 && w > 0 && hgt > 0 && name.starts_with("\\\\.\\DISPLAY"), "{name}");
    }

    #[test]
    fn exe_name_of_self() {
        let n = process_exe_name(std::process::id()).unwrap();
        assert!(n.ends_with(".exe"), "{n}");
        assert!(is_process_alive(std::process::id()));
        assert!(!is_process_alive(0));
    }
}
