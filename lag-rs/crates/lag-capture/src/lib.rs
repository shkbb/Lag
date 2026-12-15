//! Lag's native replay engine: WGC capture -> D3D11 BGRA->NV12 -> hardware encoder -> rolling packet
//! buffer -> MP4. Port of `InstantReplay/Services/VfrCapture/` (see docs/spec/engine.md).

// Portable replay core. Test it independently on Linux with
// RUSTUP_TOOLCHAIN=stable cargo test --locked -p lag-capture --lib
pub mod cadence;
#[cfg(windows)]
pub mod carry;
#[cfg(windows)]
pub mod convert;
#[cfg(windows)]
pub mod d3d;
#[cfg(windows)]
pub mod detect;
#[cfg(windows)]
pub mod encoder;
#[cfg(windows)]
pub mod engine;
#[cfg(windows)]
mod engine_impl;
#[cfg(windows)]
pub mod mux;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod perf_guard;
pub mod ring;
#[cfg(windows)]
pub mod stall;
#[cfg(windows)]
pub mod wgc;
