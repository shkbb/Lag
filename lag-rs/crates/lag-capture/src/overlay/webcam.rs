//! The cameras of the PC.
#[cfg(target_os = "linux")]
#[path = "webcam/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "webcam/windows.rs"]
mod os;
pub use os::WebcamCaptureSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}
impl std::fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
struct CameraMode {
    width: u32,
    height: u32,
    fps: f64,
    compressed: bool,
}
/// Index of the camera mode closest to `want` = (width, height, fps), zeros = Auto (~640 wide at ~30 fps).
/// Order: nearest size (by height when one is asked for), then the rate nearest the wanted one (ties: the
/// faster), then uncompressed (no MJPG decode). Modes under 15 fps only when nothing else exists.
/// C# took the LOWEST rate >= 15, so a camera offering 15/30/60 always streamed at 15 fps and the
/// picture-in-picture stuttered over a 60 fps recording (settings audit 2026-11-17: StreamCam -> 640x480@15).
fn pick_mode(modes: &[CameraMode], want: (u32, u32, u32)) -> Option<usize> {
    let (ww, wh, wf) = if want.0 == 0 { (640, 0, 30) } else { want };
    let rate_rank = |fps: f64| ((fps - wf as f64).abs() * 100.0) as i64 * 2 + i64::from(fps < wf as f64);
    let size_rank = |m: &CameraMode| {
        if wh > 0 {
            m.height.abs_diff(wh) * 4 + m.width.abs_diff(ww)
        } else {
            m.width.abs_diff(ww)
        }
    };
    (0..modes.len()).min_by_key(|&i| {
        let m = &modes[i];
        (m.fps < 14.5, size_rank(m), rate_rank(m.fps), m.compressed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_choice() {
        let m = |width, height, fps, compressed| CameraMode { width, height, fps, compressed };
        let cam = [
            m(640, 480, 15.0, false),
            m(640, 480, 30.0, false),
            m(640, 480, 60.0, true),
            m(1280, 720, 30.0, false),
            m(1280, 720, 60.0, true),
            m(1280, 720, 60.0, false),
            m(1920, 1080, 30.0, true),
            m(1920, 1080, 60.0, true),
            m(160, 120, 5.0, false),
        ];
        let pick = |w| cam[pick_mode(&cam, w).unwrap()];
        assert_eq!(pick((0, 0, 0)), m(640, 480, 30.0, false)); // Auto: modest, 30 fps (not 15)
        assert_eq!(pick((1280, 720, 60)), m(1280, 720, 60.0, false)); // uncompressed wins a tie
        assert_eq!(pick((1920, 1080, 60)), m(1920, 1080, 60.0, true));
        assert_eq!(pick((1920, 1080, 30)), m(1920, 1080, 30.0, true));
        // a 720p-only camera asked for 1080p60 gets its 720p60
        let small = [m(1280, 720, 30.0, false), m(1280, 720, 60.0, false), m(640, 480, 30.0, false)];
        assert_eq!(small[pick_mode(&small, (1920, 1080, 60)).unwrap()], m(1280, 720, 60.0, false));
        // only a slow mode exists -> still used
        assert_eq!(pick_mode(&[m(640, 480, 10.0, false)], (0, 0, 0)), Some(0));
        assert_eq!(pick_mode(&[], (0, 0, 0)), None);
    }
}
