//! Lag's native replay engine: WGC capture -> D3D11 BGRA->NV12 -> hardware encoder -> rolling packet
//! buffer -> MP4. Port of `InstantReplay/Services/VfrCapture/` (see docs/spec/engine.md).

// Portable replay core. Test it independently on Linux with
// RUSTUP_TOOLCHAIN=stable cargo test --locked -p lag-capture --lib
#[cfg(windows)]
mod bridge;
pub mod cadence;
pub mod carry;
#[cfg(windows)]
pub mod convert;
#[cfg(windows)]
pub mod d3d;
pub mod detect;
pub mod encoder;
pub mod engine;
mod engine_impl;
pub mod hdr;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod mux;
pub mod overlay;
#[cfg(windows)]
pub mod perf_guard;
pub mod ring;
#[cfg(windows)]
pub mod several;
#[cfg(windows)]
pub mod shade;
pub mod stall;
#[cfg(windows)]
pub mod wgc;

/// The graphics card everything runs on, and a captured picture on it.
#[cfg(target_os = "linux")]
pub use linux::gl::{Device, Frame};
#[cfg(windows)]
pub use {d3d::D3D11Context as Device, windows::Win32::Graphics::Direct3D11::ID3D11Texture2D as Frame};
