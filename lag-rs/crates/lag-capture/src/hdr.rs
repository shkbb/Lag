//! Screens in HDR mode.
use lag_ffi::media::Hdr10;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::{forget, is_on, screen, still};

/// A monitor in HDR mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// The white of ordinary windows, in nits ("SDR content brightness" in the settings of Windows).
    pub white: f32,
    pub mastering: Hdr10,
}

/// BT.2408: where ordinary white belongs in HDR.
pub const USUAL_WHITE: f32 = 203.;

/// On Linux the desktops hand over ordinary pictures, whatever the screen shows: KWin and Mutter turn HDR into sRGB
/// before a program gets it, and the portal has no way to ask for more.
#[cfg(target_os = "linux")]
pub fn is_on() -> bool {
    false
}
pub use crate::engine_impl::is_hdr_refused as is_refused;

/// FFmpeg filters that make an ordinary picture of an HDR clip's: light up to ordinary white stays as it is, the
/// brighter is bent to fit (as `shade.rs` does while recording). `format=yuv420p` or the like follows.
pub const TO_SDR: &str = "zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,\
                          tonemap=mobius:param=0.8:desat=0,zscale=t=iec61966-2-1:m=bt709:r=tv,\
                          setparams=color_trc=bt709";
