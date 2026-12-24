//! What Lag draws into the recording: the camera, the pressed keys, the PC's load.
#[cfg(windows)]
pub mod gpu_usage;
pub mod keystroke;
pub mod stats;
pub mod webcam;

/// The compositor that draws them on the card.
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;
pub use os::OverlayCompositor;

#[derive(Debug, Clone)]
pub struct OverlayOptions {
    pub webcam_enabled: bool,
    pub webcam_device_id: Option<String>,
    pub webcam_x: f64,
    pub webcam_y: f64,
    pub webcam_scale: f64,
    /// (width, height, fps) requested from the camera; zeros = Auto.
    pub webcam_format: (u32, u32, u32),
    pub keys_enabled: bool,
    pub keys_x: f64,
    pub keys_y: f64,
    pub keys_scale: f64,
    pub stats_enabled: bool,
    pub stats_x: f64,
    pub stats_y: f64,
    pub stats_scale: f64,
    pub stats_detail: i32,
}
impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            webcam_enabled: false,
            webcam_device_id: None,
            webcam_x: 0.97,
            webcam_y: 0.95,
            webcam_scale: 0.24,
            webcam_format: (0, 0, 0),
            keys_enabled: false,
            keys_x: 0.03,
            keys_y: 0.95,
            keys_scale: 0.20,
            stats_enabled: false,
            stats_x: 0.5,
            stats_y: 0.02,
            stats_scale: 0.045,
            stats_detail: 1,
        }
    }
}
impl OverlayOptions {
    pub fn any_enabled(&self) -> bool {
        self.webcam_enabled || self.keys_enabled || self.stats_enabled
    }
}
const KEY_ROWS: &[&[(&str, &str, f32)]] = &[
    &[("Esc", "Esc", 1.), ("1", "1", 1.), ("2", "2", 1.), ("3", "3", 1.), ("4", "4", 1.), ("5", "5", 1.)],
    &[("Tab", "Tab", 1.5), ("Q", "Q", 1.), ("W", "W", 1.), ("E", "E", 1.), ("R", "R", 1.), ("T", "T", 1.)],
    &[("Caps", "Caps", 1.75), ("A", "A", 1.), ("S", "S", 1.), ("D", "D", 1.), ("F", "F", 1.), ("G", "G", 1.)],
    &[("Shift", "Shift", 2.25), ("Z", "Z", 1.), ("X", "X", 1.), ("C", "C", 1.), ("V", "V", 1.), ("B", "B", 1.)],
    &[("Ctrl", "Ctrl", 1.25), ("Alt", "Alt", 1.25), ("Space", "", 3.5)],
];
fn stats_text(s: stats::Snapshot, detail: i32) -> String {
    match detail {
        0 => format!("{} FPS", s.fps),
        1 => format!("{} FPS   CPU {}%   GPU {}%", s.fps, s.cpu_percent, s.gpu_percent),
        _ => format!(
            "{} FPS   CPU {}%   GPU {}%   RAM {:.1}/{:.1} GB",
            s.fps, s.cpu_percent, s.gpu_percent, s.ram_used_gb, s.ram_total_gb
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stat_strings_and_options_match_csharp() {
        let s = stats::Snapshot { fps: 60, cpu_percent: 27, gpu_percent: 91, ram_used_gb: 12.25, ram_total_gb: 32. };
        assert_eq!(stats_text(s, 0), "60 FPS");
        assert_eq!(stats_text(s, 1), "60 FPS   CPU 27%   GPU 91%");
        assert_eq!(stats_text(s, 2), "60 FPS   CPU 27%   GPU 91%   RAM 12.2/32.0 GB");
        assert!(!OverlayOptions::default().any_enabled());
        assert_eq!(KEY_ROWS.len(), 5);
        assert_eq!(KEY_ROWS[4][2], ("Space", "", 3.5));
    }
}
