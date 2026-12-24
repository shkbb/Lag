//! What Windows tells about the machine: known folders, DXGI, GDI, WASAPI, the registry. Read-only probes.
use super::{GpuProfile, MicrophoneInfo, MonitorInfo, GIB};
use std::path::{Path, PathBuf};
use windows::{
    core::{w, BOOL, GUID, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
            Gdi::*,
        },
        Media::Audio::*,
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{Com::*, Registry::*, SystemInformation::*},
        UI::Shell::{
            FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
        },
    },
};

/// The decimal sign of the Windows user culture.
pub(super) fn decimal_separator() -> String {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL};
    let mut buffer = [0u16; 16];
    // A null locale name selects LOCALE_NAME_USER_DEFAULT. No global locale state is changed.
    let count = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SDECIMAL, Some(&mut buffer)) };
    if count > 1 {
        utf16(&buffer)
    } else {
        ".".into()
    }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn utf16(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}
unsafe fn take_string(p: PWSTR) -> String {
    let text = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0.cast())) };
    text
}
fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the shell returns an allocated null-terminated UTF-16 string, freed exactly once.
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().map(|p| PathBuf::from(take_string(p))) }
}
pub fn documents() -> Option<PathBuf> {
    known_folder(&FOLDERID_Documents)
}
pub fn local_appdata() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}
pub fn videos() -> Option<PathBuf> {
    known_folder(&FOLDERID_Videos)
}
/// Settings and themes: `%APPDATA%`.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// DXGI output identity, useful for binding capture/vblank without changing GDI monitor order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputInfo {
    pub adapter_index: i32,
    pub output_index: u32,
    pub device_name: String,
    pub attached_to_desktop: bool,
}
pub fn get_dxgi_outputs() -> Vec<OutputInfo> {
    let mut found = Vec::new();
    // SAFETY: DXGI COM interfaces own their references; API structures are initialized by DXGI.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return found;
        };
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            let mut j = 0;
            while let Ok(output) = adapter.EnumOutputs(j) {
                if let Ok(d) = output.GetDesc() {
                    found.push(OutputInfo {
                        adapter_index: i as i32,
                        output_index: j,
                        device_name: utf16(&d.DeviceName),
                        attached_to_desktop: d.AttachedToDesktop.as_bool(),
                    });
                }
                j += 1;
            }
            i += 1;
        }
    }
    found
}
pub(super) fn probe_gpus() -> Vec<GpuProfile> {
    let mut found = Vec::new();
    // SAFETY: DXGI interfaces are RAII-owned and GetDesc1 fills its own value.
    let result = unsafe {
        (|| -> windows::core::Result<()> {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut i = 0;
            while let Ok(adapter) = factory.EnumAdapters1(i) {
                let d = adapter.GetDesc1()?;
                if d.VendorId != 0x1414 {
                    found.push(GpuProfile {
                        index: i as i32,
                        name: utf16(&d.Description),
                        vendor_id: d.VendorId,
                        dedicated_vram_bytes: d.DedicatedVideoMemory as i64,
                        shared_memory_bytes: d.SharedSystemMemory as i64,
                    });
                }
                i += 1;
            }
            Ok(())
        })()
    };
    if let Err(e) = result {
        log::info!("[HardwareProfiler] GPU probe failed: {e}");
    }
    found
}
pub fn query_refresh_rate(device: &str) -> u32 {
    let device = wide(device);
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: NUL-terminated input, correctly sized writable DEVMODEW.
    if unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool()
        && mode.dmDisplayFrequency > 1
    {
        mode.dmDisplayFrequency
    } else {
        0
    }
}
pub fn query_monitor_stable_id(device: &str) -> String {
    let device = wide(device);
    let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    // EDD_GET_DEVICE_INTERFACE_NAME = 1: DeviceID is the PnP interface path, not hardware ID.
    if unsafe { EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut dd, 1) }.as_bool() {
        utf16(&dd.DeviceID)
    } else {
        String::new()
    }
}
fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() },
        ..Default::default()
    };
    // SAFETY: MONITORINFOEXW begins with MONITORINFO and cbSize selects the larger structure.
    unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool().then_some(info)
}
unsafe extern "system" fn enumerate_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    if let Some(info) = monitor_info(monitor) {
        // SAFETY: EnumDisplayMonitors invokes this synchronously, while the Vec is exclusively borrowed.
        let list = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
        let name = utf16(&info.szDevice);
        let bounds = info.monitorInfo.rcMonitor;
        list.push(MonitorInfo {
            index: list.len() as i32,
            x: bounds.left,
            y: bounds.top,
            width: (bounds.right - bounds.left) as u32,
            height: (bounds.bottom - bounds.top) as u32,
            is_primary: info.monitorInfo.dwFlags & 1 != 0,
            refresh_rate: query_refresh_rate(&name),
            stable_id: query_monitor_stable_id(&name),
            device_name: name,
            on_desk: (0, 0),
        });
    }
    BOOL(1)
}
pub(super) fn monitors() -> Vec<MonitorInfo> {
    let mut list = Vec::new();
    // SAFETY: callback data remains valid for the synchronous enumeration.
    let _ = unsafe {
        EnumDisplayMonitors(None, None, Some(enumerate_monitor), LPARAM(&mut list as *mut Vec<MonitorInfo> as isize))
    };
    list
}
/// Read-only monitor lookup; accepts a borrowed existing HWND and never creates a window.
pub fn get_window_monitor(hwnd: HWND) -> HMONITOR {
    if hwnd.0.is_null() {
        HMONITOR::default()
    } else {
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
    }
}
pub fn get_window_refresh_rate(hwnd: HWND) -> u32 {
    monitor_info(get_window_monitor(hwnd)).map_or(0, |i| query_refresh_rate(&utf16(&i.szDevice)))
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
fn endpoints(flow: EDataFlow, list: &mut Vec<MicrophoneInfo>) -> windows::core::Result<()> {
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
    // SAFETY: COM calls operate on owned interfaces. Balance successful CoInitializeEx (incl S_FALSE),
    // leaving an existing STA apartment intact when initialization returns RPC_E_CHANGED_MODE.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _guard = ComGuard(hr.is_ok());
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let endpoint = devices.Item(i)?;
            let id = take_string(endpoint.GetId()?);
            let store = endpoint.OpenPropertyStore(STGM_READ)?;
            let mut property = store.GetValue(&PKEY_Device_FriendlyName)?;
            let name = PropVariantToStringAlloc(&property).map(|p| take_string(p));
            let _ = PropVariantClear(&mut property);
            list.push(MicrophoneInfo { id, name: name? });
        }
        Ok(())
    }
}
pub(super) fn microphones() -> Result<Vec<MicrophoneInfo>, String> {
    devices(eCapture)
}
pub(super) fn outputs() -> Result<Vec<MicrophoneInfo>, String> {
    devices(eRender)
}
fn devices(flow: EDataFlow) -> Result<Vec<MicrophoneInfo>, String> {
    let mut list = Vec::new();
    match endpoints(flow, &mut list) {
        // one unreadable device does not hide the ones before it
        Err(e) if list.is_empty() => Err(e.to_string()),
        Err(e) => {
            log::debug!("[HardwareDetector] WASAPI enumeration stopped early: {e}");
            Ok(list)
        }
        Ok(()) => Ok(list),
    }
}

pub(super) fn cpu_name() -> Option<String> {
    registry_string(w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), w!("ProcessorNameString"))
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().into())
}
pub(super) fn memory_bytes() -> Option<u64> {
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok().then_some(memory.ullTotalPhys)
}
/// (drive root, free GiB, total GiB)
pub(super) fn disk(path: &Path) -> Option<(String, f64, f64)> {
    let mut root = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::Prefix(_) | std::path::Component::RootDir => root.push(part),
            _ => break,
        }
    }
    let root = root.to_string_lossy().into_owned();
    let root_wide = wide(&root);
    let (mut free, mut total) = (0, 0);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(root_wide.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((root, free as f64 / GIB, total as f64 / GIB))
}
pub(crate) fn os_name() -> String {
    let build = registry_string(w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"))
        .unwrap_or_else(|| "?".into());
    format!("Microsoft Windows NT 10.0.{build}.0")
}
pub(crate) fn machine_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}
fn registry_string(key: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut bytes = 0;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, value, RRF_RT_REG_SZ, None, None, Some(&mut bytes)) }.ok().ok()?;
    let mut data = vec![0u16; bytes as usize / 2];
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    Some(utf16(&data))
}
