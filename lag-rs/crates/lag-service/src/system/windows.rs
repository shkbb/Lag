//! `system.rs` on Windows.
use super::FileQuestion;
use std::{
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::Path,
    process::Command,
    time::SystemTime,
};
use windows::{
    core::{w, Interface, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            MONITOR_DEFAULTTOPRIMARY,
        },
        Media::timeBeginPeriod,
        System::{Com::*, Threading::*},
        UI::{
            HiDpi::{
                GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                MDT_EFFECTIVE_DPI,
            },
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT},
            Shell::{Common::COMDLG_FILTERSPEC, *},
            WindowsAndMessaging::*,
        },
    },
};

/// Before ANY window or monitor query: per-monitor DPI awareness (C# app.manifest PerMonitorV2). Without it
/// monitors are reported in logical pixels (3440x1440 @125% -> 2752x1152).
pub fn prepare() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
/// Sleeps last as long as they are asked to: 1 ms, not the 15.6 ms of Windows. The encoders wait for their frames
/// that way.
pub fn raise_timer_resolution() {
    // Windows 11 takes this back from programs whose windows are hidden, which is what Lag is during a game
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    let size = std::mem::size_of_val(&state) as u32;
    // SAFETY: plain calls about this process; `state` lives through the first one.
    unsafe {
        let _ = timeBeginPeriod(1);
        // older Windows does not know it, and does not need it
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), size);
    }
}
/// Ends this process without running thread-local destructors: they would touch threads Windows has already
/// torn down.
pub fn end_process() -> ! {
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::abort()
}

/// Holds the named mutex for the process lifetime.
pub struct SingleInstance(HANDLE);
impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
/// Same mutex name as the C# app, so the C# and Rust builds also exclude each other.
pub fn acquire_single_instance() -> Option<SingleInstance> {
    unsafe {
        let h = CreateMutexW(None, true, w!("LagAppSingleInstanceMutex")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(SingleInstance(h))
    }
}
pub fn process_alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0;
        // STILL_ACTIVE; a finished process can still be opened while somebody holds it
        let alive = GetExitCodeProcess(h, &mut code).is_err() || code == 259;
        let _ = CloseHandle(h);
        alive
    }
}
/// Ends another process of Lag's own (the old preview of a theme) at once.
pub fn end_other(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 0);
            let _ = CloseHandle(h);
        }
    }
}
/// Shift held while Lag starts: Lag's own interface for this run (a theme that hides everything).
pub fn safe_start() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 }
}
/// A blocking error box for the few failures Lag cannot start without (no window of its own exists yet).
pub fn fatal_message(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("Lag"), MB_OK | MB_ICONERROR);
    }
}
/// Where a window of `width` x `height` (logical) is in the middle of the monitor under the cursor.
pub fn splash_position(width: f32, height: f32) -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        let w = (width * dx as f32 / 96.0) as i32;
        let h = (height * dx as f32 / 96.0) as i32;
        let r = info.rcWork;
        Some((r.left + (r.right - r.left - w) / 2, r.top + (r.bottom - r.top - h) / 2))
    }
}

pub(super) fn make_quiet(command: &mut Command, background: bool) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL: u32 = 0x0000_4000;
    command.creation_flags(CREATE_NO_WINDOW | if background { BELOW_NORMAL } else { 0 });
}

pub fn show_in_folder(file: &Path) {
    if let Err(e) = Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", file.display())).spawn() {
        log::debug!("Failed to show the file in its folder: {e}");
    }
}
pub fn open_folder(dir: &Path) {
    let path = HSTRING::from(dir);
    let res = unsafe { ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL) };
    if (res.0 as isize) <= 32 {
        log::debug!("Failed to open folder: ShellExecuteW returned {}", res.0 as isize);
    }
}

pub fn to_recycle_bin(path: &Path) -> Result<(), String> {
    // a double-NUL-terminated list of one path
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() || path.exists() {
        return Err(format!("{} ({r})", path.display()));
    }
    Ok(())
}

/// When a clip was recorded: the file's creation time.
pub fn recorded_at(meta: &std::fs::Metadata) -> SystemTime {
    meta.created().or_else(|_| meta.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}
/// A clip that came back from the cloud keeps its date.
pub fn set_recorded_at(file: &Path, when: SystemTime) -> std::io::Result<()> {
    use std::os::windows::fs::FileTimesExt;
    let times = std::fs::FileTimes::new().set_modified(when).set_created(when);
    std::fs::File::options().write(true).open(file)?.set_times(times)
}

struct Apartment;
impl Apartment {
    fn enter() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().ok()?;
        Some(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}
fn chosen(dialog: &IFileDialog, owner: isize) -> Option<String> {
    let owner = (owner != 0).then_some(HWND(owner as *mut _));
    unsafe {
        dialog.Show(owner).ok()?;
        let name: PWSTR = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let result = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        result
    }
}
pub(super) fn ask_for_folder(title: &str, current: &str) -> Option<String> {
    let _com = Apartment::enter()?;
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(title));
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(current), None) {
            let _ = dialog.SetFolder(&item);
        }
        chosen(&dialog.cast().ok()?, 0)
    }
}
pub(super) fn ask_for_file(q: &FileQuestion) -> Option<String> {
    let _com = Apartment::enter()?;
    let (kind, patterns) = (HSTRING::from(q.kind), HSTRING::from(q.patterns));
    let spec = [COMDLG_FILTERSPEC { pszName: PCWSTR(kind.as_ptr()), pszSpec: PCWSTR(patterns.as_ptr()) }];
    unsafe {
        let dialog: IFileDialog = match q.save_as {
            Some(name) => {
                let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                let _ = d.SetFileName(&HSTRING::from(name));
                let _ = d.SetDefaultExtension(&HSTRING::from(q.extension));
                d.cast().ok()?
            }
            None => {
                let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                let _ = d.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR);
                d.cast().ok()?
            }
        };
        if let Some(title) = q.title {
            let _ = dialog.SetTitle(&HSTRING::from(title));
        }
        let _ = dialog.SetFileTypes(&spec);
        chosen(&dialog, q.owner)
    }
}

/// Something full screen that is not Lag is in front (a game, a video).
pub fn full_screen_in_front() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        // the desktop itself covers the monitor too
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if class == "Progman" || class == "WorkerW" {
            return false;
        }
        // a maximised window with a frame (a browser, an editor) covers a monitor without a taskbar too: not a game.
        // Full screen = borderless over the whole monitor (games, a video on F11).
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if IsZoomed(fg).as_bool() || style & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}
