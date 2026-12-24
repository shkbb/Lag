//! Mirrors Services/HardwareDetector.cs and Services/HardwareProfiler.cs.
//! What Lag asks about the machine, the same on every OS; `hardware/windows.rs` (Win32/DXGI/WASAPI) and
//! `hardware/linux.rs` (/sys, /proc, XDG, PipeWire) answer, read-only. Encoder availability is supplied by the
//! capture engine.

use std::{
    fmt,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
#[path = "hardware/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "hardware/windows.rs"]
mod os;
#[cfg(windows)]
pub use os::{
    config_dir, documents, get_dxgi_outputs, get_window_monitor, get_window_refresh_rate, local_appdata,
    query_monitor_stable_id, query_refresh_rate, videos, OutputInfo,
};
#[cfg(target_os = "linux")]
pub use os::{config_dir, documents, local_appdata, pictures, sandboxed, videos};
pub(crate) use os::{machine_name, os_name};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// `F1` formatting follows the user's system locale, as C# interpolated labels do.
pub fn fixed_one(value: f64) -> String {
    format!("{value:.1}").replace('.', &os::decimal_separator())
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct GpuProfile {
    pub index: i32,
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_vram_bytes: i64,
    pub shared_memory_bytes: i64,
}
impl GpuProfile {
    pub fn vendor(&self) -> String {
        match self.vendor_id {
            0x10de => "NVIDIA".into(),
            0x1002 => "AMD".into(),
            0x8086 => "Intel".into(),
            0x1414 => "Microsoft (software)".into(),
            id => format!("0x{id:04X}"),
        }
    }
    pub fn vram_gib(&self) -> f64 {
        self.dedicated_vram_bytes as f64 / GIB
    }
    pub fn is_integrated(&self) -> bool {
        self.dedicated_vram_bytes < 1024 * 1024 * 1024
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub index: i32,
    pub name: String,
}
impl fmt::Display for GpuInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

pub fn probe_gpus() -> Vec<GpuProfile> {
    os::probe_gpus()
}
pub fn get_gpu_adapters() -> Vec<GpuInfo> {
    let mut gpus: Vec<_> = probe_gpus().into_iter().map(|g| GpuInfo { index: g.index, name: g.name }).collect();
    if gpus.is_empty() {
        gpus.push(GpuInfo { index: 0, name: "Default GPU".into() });
    }
    gpus
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub index: i32,
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
    pub refresh_rate: u32,
    pub stable_id: String,
    /// Where it stands on the desktop. All of them at 0, 0: nobody says.
    pub x: i32,
    pub y: i32,
    /// Its size in the units of `x` and `y`, where the desktop counts in its own (a scaled screen on Wayland); 0 =
    /// pixels.
    pub on_desk: (u32, u32),
}
/// The monitors as `screens` lays them out. A monitor is known by its own identity, or by its port where it has none or
/// shares it with another one.
pub fn screens_of(monitors: &[MonitorInfo]) -> Vec<crate::screens::Screen> {
    let id = |m: &MonitorInfo| {
        let same = monitors.iter().filter(|o| o.stable_id == m.stable_id).count();
        if m.stable_id.is_empty() || same > 1 { &m.device_name } else { &m.stable_id }.clone()
    };
    let screen = |m: &MonitorInfo| crate::screens::Screen {
        id: id(m),
        x: m.x,
        y: m.y,
        width: if m.on_desk.0 > 0 { m.on_desk.0 } else { m.width },
        height: if m.on_desk.1 > 0 { m.on_desk.1 } else { m.height },
        is_primary: m.is_primary,
    };
    let mut screens: Vec<_> = monitors.iter().map(screen).collect();
    crate::screens::in_pixels(&mut screens, &monitors.iter().map(|m| Some((m.width, m.height))).collect::<Vec<_>>());
    screens
}
#[cfg(target_os = "linux")]
static DESKTOP: std::sync::OnceLock<fn() -> Vec<MonitorInfo>> = std::sync::OnceLock::new();
/// Who knows what the kernel does not tell: the places, the modes in use (lag-capture, it talks to the desktop).
#[cfg(target_os = "linux")]
pub fn ask_desktop(monitors: fn() -> Vec<MonitorInfo>) {
    let _ = DESKTOP.set(monitors);
}
/// The desktop's monitors, each with the identity the kernel reads from it.
#[cfg(target_os = "linux")]
pub fn with_identity(desktop: Vec<MonitorInfo>) -> Vec<MonitorInfo> {
    identified(desktop, os::monitors())
}
#[cfg(any(target_os = "linux", test))]
fn identified(mut desktop: Vec<MonitorInfo>, mut plugged_in: Vec<MonitorInfo>) -> Vec<MonitorInfo> {
    for m in &mut desktop {
        // by the port; X11 drivers have names of their own for them, then the only one of that size
        let same_size = |o: &MonitorInfo| (o.width, o.height) == (m.width, m.height);
        let only = plugged_in.iter().filter(|o| same_size(o)).count() == 1;
        let port = plugged_in.iter().position(|o| o.device_name == m.device_name);
        let found = port.or_else(|| plugged_in.iter().position(|o| only && same_size(o)));
        if let Some(found) = found {
            m.stable_id = plugged_in.swap_remove(found).stable_id;
        }
    }
    desktop
}
const NO_NAME: &str = "Default Display";
impl MonitorInfo {
    /// For people, in Lag's language: `Display 2 · 3440×1440 · 165 Hz · primary`. Linux names its outputs ("HDMI-A-1").
    pub fn label(&self) -> String {
        let name = match self.device_name.strip_prefix(r"\\.\DISPLAY") {
            Some(number) => format!("{} {number}", crate::i18n::tr("Settings_Display")),
            // no display was found
            None if self.device_name == NO_NAME => crate::i18n::tr("Settings_Display").to_owned(),
            None => self.device_name.clone(),
        };
        let mut label = format!("{name} · {}×{}", self.width, self.height);
        if self.refresh_rate > 0 {
            label += &format!(" · {} Hz", self.refresh_rate);
        }
        if self.is_primary {
            label += &format!(" · {}", crate::i18n::tr("Display_Primary"));
        }
        label
    }
}
impl fmt::Display for MonitorInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hz = if self.refresh_rate > 0 { format!(" @{}Hz", self.refresh_rate) } else { String::new() };
        write!(
            f,
            "{} ({}x{}{}){}",
            self.device_name,
            self.width,
            self.height,
            hz,
            if self.is_primary { " [Primary]" } else { "" }
        )
    }
}
pub fn get_available_monitors() -> Vec<MonitorInfo> {
    #[cfg(not(target_os = "linux"))]
    let mut list = os::monitors();
    #[cfg(target_os = "linux")]
    let mut list = match DESKTOP.get().map(|ask| ask()) {
        Some(desktop) if !desktop.is_empty() => with_identity(desktop),
        _ => os::monitors(),
    };
    if list.is_empty() {
        log::debug!("[HardwareDetector] No monitors detected via native APIs. Using 1920x1080 default.");
        list.push(MonitorInfo {
            device_name: NO_NAME.into(),
            width: 1920,
            height: 1080,
            is_primary: true,
            ..Default::default()
        });
    }
    list
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneInfo {
    pub id: String,
    pub name: String,
}
pub type OutputDeviceInfo = MicrophoneInfo;
pub fn get_microphones() -> Vec<MicrophoneInfo> {
    let mut mics = os::microphones().unwrap_or_else(|e| {
        log::debug!("[HardwareDetector] mic enumeration failed: {e}");
        Vec::new()
    });
    if mics.is_empty() {
        mics.push(MicrophoneInfo { id: "default".into(), name: "Default Microphone".into() });
    }
    mics
}
pub fn get_output_devices() -> Vec<OutputDeviceInfo> {
    os::outputs().unwrap_or_else(|e| {
        log::debug!("[HardwareDetector] output enumeration failed: {e}");
        Vec::new()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecTier {
    Av1,
    Hevc,
    H264,
}
/// Results of actually opening encoders in the capture service, in its original preference order.
#[derive(Debug, Clone)]
pub struct EncoderCapability {
    pub friendly_name: String,
    pub tier: CodecTier,
    pub is_hardware: bool,
}
#[derive(Debug, Default, Clone)]
pub struct MachineProfile {
    pub gpus: Vec<GpuProfile>,
    pub primary_gpu: Option<GpuProfile>,
    pub hardware_encoders: Vec<String>,
    pub has_av1: bool,
    pub has_hevc: bool,
    pub has_h264: bool,
    pub cpu_name: String,
    pub cpu_logical_cores: i32,
    pub ram_gib: f64,
    pub library_drive: String,
    pub disk_free_gib: f64,
    pub disk_total_gib: f64,
    pub monitor_width: i32,
    pub monitor_height: i32,
    pub monitor_hz: i32,
}
impl MachineProfile {
    /// The capture engine supplies its cached EncoderSelector probe results. No benchmarks run here.
    pub fn capture(library_path: Option<&Path>, encoders: &[EncoderCapability]) -> Self {
        let gpus = probe_gpus();
        // Preserve first adapter on equal VRAM, matching stable OrderByDescending().FirstOrDefault().
        let primary_gpu = gpus
            .iter()
            .enumerate()
            .max_by_key(|(i, g)| (g.dedicated_vram_bytes, std::cmp::Reverse(*i)))
            .map(|(_, g)| g.clone());
        let cpu_name = os::cpu_name().unwrap_or_else(|| "Unknown CPU".into());
        let ram_gib = os::memory_bytes().map_or(0.0, |b| b as f64 / GIB);
        let (library_drive, disk_free_gib, disk_total_gib) = probe_disk(library_path);
        let monitors = get_available_monitors();
        let monitor = monitors.iter().find(|m| m.is_primary).or_else(|| monitors.first());
        Self {
            primary_gpu,
            gpus,
            hardware_encoders: encoders.iter().filter(|e| e.is_hardware).map(|e| e.friendly_name.clone()).collect(),
            has_av1: encoders.iter().any(|e| e.tier == CodecTier::Av1),
            has_hevc: encoders.iter().any(|e| e.tier == CodecTier::Hevc),
            has_h264: encoders.iter().any(|e| e.tier == CodecTier::H264),
            cpu_name,
            cpu_logical_cores: std::thread::available_parallelism().map_or(1, |n| n.get() as i32),
            ram_gib,
            library_drive,
            disk_free_gib,
            disk_total_gib,
            monitor_width: monitor.map_or(0, |m| m.width as i32),
            monitor_height: monitor.map_or(0, |m| m.height as i32),
            monitor_hz: monitor.map_or(0, |m| m.refresh_rate as i32),
        }
    }
    pub fn describe(&self) -> String {
        let mut lines = vec!["===== Hardware profile =====".into()];
        for g in &self.gpus {
            lines.push(format!(
                "  GPU{}: {} [{}] VRAM {} GiB{}{}",
                g.index,
                g.name,
                g.vendor(),
                fixed_one(g.vram_gib()),
                if g.is_integrated() { " (integrated)" } else { "" },
                if self.primary_gpu.as_ref() == Some(g) { "  <- primary" } else { "" }
            ));
        }
        lines.push(format!(
            "  HW encoders: {}",
            if self.hardware_encoders.is_empty() {
                "none (CPU x264 only)".into()
            } else {
                self.hardware_encoders.join(", ")
            }
        ));
        let yes = |b| if b { "yes" } else { "no" };
        lines.push(format!(
            "  Codecs: AV1={} HEVC={} H264={}",
            yes(self.has_av1),
            yes(self.has_hevc),
            yes(self.has_h264)
        ));
        lines.push(format!("  CPU: {} ({} logical)", self.cpu_name, self.cpu_logical_cores));
        lines.push(format!("  RAM: {} GiB", fixed_one(self.ram_gib)));
        lines.push(format!(
            "  Disk ({}): {} GiB free / {} GiB",
            self.library_drive,
            fixed_one(self.disk_free_gib),
            fixed_one(self.disk_total_gib)
        ));
        lines.push(format!("  Monitor: {}x{} @ {}Hz", self.monitor_width, self.monitor_height, self.monitor_hz));
        lines.push("============================".into());
        lines.join("\r\n")
    }
    pub fn log_report(&self) {
        log::info!("{}", self.describe());
    }
}
fn probe_disk(path: Option<&Path>) -> (String, f64, f64) {
    path.filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .or_else(|| videos().map(|p| p.join("Lag")))
        .and_then(|p| std::path::absolute(p).ok())
        .and_then(|p| os::disk(&p))
        .unwrap_or_else(|| ("?".into(), 0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headless_read_only_probes() {
        let p = MachineProfile::capture(
            None,
            &[EncoderCapability {
                friendly_name: "H.264 (CPU / x264)".into(),
                tier: CodecTier::H264,
                is_hardware: false,
            }],
        );
        assert!(p.cpu_logical_cores > 0);
        assert!(p.ram_gib > 0.0);
        assert!(p.has_h264);
        assert!(p.hardware_encoders.is_empty());
        assert!(!get_gpu_adapters().is_empty());
        assert!(!get_available_monitors().is_empty());
        #[cfg(windows)]
        {
            assert_eq!(get_window_refresh_rate(windows::Win32::Foundation::HWND::default()), 0);
            for output in get_dxgi_outputs() {
                assert!(output.device_name.starts_with(r"\\.\DISPLAY"));
            }
        }
        assert!(p.disk_total_gib > 0.0 && p.disk_free_gib <= p.disk_total_gib);
        assert!(!get_microphones().is_empty());
        let _ = get_output_devices();
        assert!(p.describe().contains("H264=yes\r\n"));
    }
    #[test]
    fn the_desktops_monitors_keep_their_identity() {
        let monitor = |name: &str, size: (u32, u32), id: &str| MonitorInfo {
            device_name: name.into(),
            width: size.0,
            height: size.1,
            stable_id: id.into(),
            ..Default::default()
        };
        let kernel = [monitor("DP-1", (2560, 1440), "A"), monitor("HDMI-A-1", (1920, 1080), "B")];
        let ids = |desktop| identified(desktop, kernel.to_vec()).into_iter().map(|m| m.stable_id).collect::<Vec<_>>();
        // the port comes first, then a driver's own name for it
        assert_eq!(ids(vec![monitor("HDMI-A-1", (1280, 720), ""), monitor("DP-1", (2560, 1440), "")]), ["B", "A"]);
        assert_eq!(ids(vec![monitor("DP-0", (2560, 1440), ""), monitor("HDMI-0", (800, 600), "")]), ["A", ""]);
        // a scaled screen: its neighbour begins where it ends
        let mut desk = [monitor("DP-1", (3840, 2160), "A"), monitor("DP-2", (1920, 1080), "B")];
        (desk[0].on_desk, desk[1].on_desk, desk[1].x) = ((1920, 1080), (1920, 1080), 1920);
        assert_eq!(screens_of(&desk).iter().map(|s| (s.x, s.width)).collect::<Vec<_>>(), [(0, 3840), (3840, 3840)]);
    }
}
