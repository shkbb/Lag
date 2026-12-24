//! Audio subsystem port of Services/VfrCapture/{WasapiAudioSource,ProcessLoopbackCapture,
//! AacAudioEncoder,NoiseGate,MicDenoiser}.cs and Services/Audio*.cs.
pub mod aac;
#[cfg(target_os = "linux")]
mod blend;
pub mod clock;
pub mod denoiser;
pub mod devices;
mod health;
pub mod monitor;
pub mod noise_gate;
mod options;
mod pcm;
#[cfg(windows)]
pub mod playback_probe;
#[cfg(target_os = "linux")]
mod pulse;
mod router;
pub mod sessions;
pub mod source;
mod stream;
pub mod tracks;
#[cfg(windows)]
pub mod wasapi;
#[cfg(target_os = "linux")]
mod wav;
pub use aac::AacAudioEncoder;
pub use denoiser::MicDenoiser;
pub use health::take_game_audio_warning;
pub use lag_ffi::media::{EncodedPacket, StreamSpec};
pub use noise_gate::NoiseGate;
pub use options::AudioSourceOptions;
pub use pcm::PcmFormat;
pub use source::{AudioControls, AudioSource};
pub use stream::ProcessLoopbackMode;
pub use tracks::AudioTracks;
#[cfg(windows)]
pub use wasapi::ProcessLoopbackCapture;
#[cfg(target_os = "linux")]
pub use wav::play_wav;
#[derive(Debug, Clone)]
pub struct AudioError(pub String);
impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AudioError {}
#[cfg(windows)]
impl From<windows_core::Error> for AudioError {
    fn from(e: windows_core::Error) -> Self {
        Self(e.to_string())
    }
}
impl From<std::io::Error> for AudioError {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}
pub type Result<T> = std::result::Result<T, AudioError>;
fn check(code: i32, what: &str) -> Result<()> {
    if code < 0 {
        Err(AudioError(format!("{what}: {}", lag_ffi::av_err_string(code))))
    } else {
        Ok(())
    }
}
