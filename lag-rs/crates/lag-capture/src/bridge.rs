//! Converted frames from the card that captures to memory, for an encoder elsewhere: on another card, or on the
//! processor. The picture is finished on the capturing card first (its size, its colours), so only what the encoder
//! really reads goes through the bus: 1.5 bytes a pixel (3 for HDR) of the clip's size instead of 4 (8) of the
//! screen's.
//!
//! A card needs a while to hand a picture over, and waiting for it would stop the capture. So a few of them are on the
//! way at the same time: a frame is started, and the ones before it are taken when they have arrived. The encoder reads
//! straight out of the memory the card wrote to.

use crate::d3d::D3D11Context;
use crate::shade::description;
use lag_ffi::ffmpeg as ff;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

/// Pictures on the way at once.
const SLOTS: usize = 5;

#[derive(PartialEq, Clone, Copy)]
enum State {
    Free,
    OnTheWay,
    /// The encoder has it; `given_back` tells when it is done.
    Lent,
}
struct Slot {
    texture: ID3D11Texture2D,
    state: State,
    pts_us: i64,
    given_back: Arc<AtomicBool>,
}
pub struct Bridge {
    context: ID3D11DeviceContext,
    slots: Vec<Slot>,
    /// The slot the next picture goes into; the oldest one on the way is found from here on.
    next: usize,
    width: i32,
    height: i32,
    ten_bits: bool,
}
unsafe extern "C" fn give_back(flag: *mut c_void, _: *mut u8) {
    // SAFETY: made by `Arc::into_raw` for exactly this call.
    unsafe { Arc::from_raw(flag as *const AtomicBool) }.store(true, Ordering::Release);
}
impl Bridge {
    pub fn new(d: &D3D11Context, width: i32, height: i32, ten_bits: bool) -> Result<Self> {
        let format = if ten_bits { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 };
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..description(width as u32, height as u32, format, D3D11_BIND_FLAG(0))
        };
        let mut slots = Vec::new();
        for _ in 0..SLOTS {
            let texture = crate::shade::texture(d, &desc)?;
            slots.push(Slot { texture, state: State::Free, pts_us: 0, given_back: Default::default() });
        }
        Ok(Self { context: d.context.clone(), slots, next: 0, width, height, ten_bits })
    }
    /// Whether the next picture has a place to go.
    pub fn has_room(&mut self) -> bool {
        self.collect(self.next);
        self.slots[self.next].state == State::Free
    }
    /// Unmaps a picture the encoder is done with.
    fn collect(&mut self, i: usize) {
        let slot = &mut self.slots[i];
        if slot.state == State::Lent && slot.given_back.load(Ordering::Acquire) {
            // SAFETY: mapped by `take`; nobody reads it any more.
            unsafe { self.context.Unmap(&slot.texture, 0) };
            slot.state = State::Free;
        }
    }
    /// Sends a picture on its way. There must be room.
    pub fn send(&mut self, picture: &ID3D11Texture2D, pts_us: i64) {
        let slot = &mut self.slots[self.next];
        // SAFETY: both textures have the same size and format; Flush hands the copy to the card now.
        unsafe {
            self.context.CopyResource(&slot.texture, picture);
            self.context.Flush();
        }
        (slot.state, slot.pts_us) = (State::OnTheWay, pts_us);
        self.next = (self.next + 1) % SLOTS;
    }
    /// The oldest picture on the way, as a frame of the encoder's, and its time. None: nothing is on the way, or it
    /// has not arrived yet (never with `wait`).
    pub unsafe fn take(&mut self, frame: *mut ff::AVFrame, wait: bool) -> std::result::Result<Option<i64>, String> {
        let found = (0..SLOTS).map(|i| (self.next + i) % SLOTS).find(|&i| self.slots[i].state == State::OnTheWay);
        let Some(i) = found else { return Ok(None) };
        let slot = &mut self.slots[i];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if wait { 0 } else { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 };
        match self.context.Map(&slot.texture, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            Err(e) => {
                slot.state = State::Free;
                return Err(format!("reading a frame back: {}", e.message()));
            }
        }
        ff::av_frame_unref(frame);
        let (data, pitch) = (mapped.pData as *mut u8, mapped.RowPitch as i32);
        let luma = pitch as usize * self.height as usize;
        slot.given_back = Arc::default();
        let flag = Arc::into_raw(slot.given_back.clone()) as *mut c_void;
        let buffer =
            ff::av_buffer_create(data, luma * 3 / 2, Some(give_back), flag, ff::AV_BUFFER_FLAG_READONLY as i32);
        slot.state = State::Lent;
        if buffer.is_null() {
            give_back(flag, data);
            return Err("av_buffer_create failed".into());
        }
        let f = &mut *frame;
        f.format = if self.ten_bits { ff::AV_PIX_FMT_P010LE } else { ff::AV_PIX_FMT_NV12 };
        (f.width, f.height) = (self.width, self.height);
        f.buf[0] = buffer;
        (f.data[0], f.data[1]) = (data, data.add(luma));
        (f.linesize[0], f.linesize[1]) = (pitch, pitch);
        Ok(Some(slot.pts_us))
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        for i in 0..SLOTS {
            self.collect(i);
            // the encoder still has it: it goes with the texture, which it does not know of
            debug_assert!(self.slots[i].state != State::Lent, "the encoder is dropped before its input");
        }
    }
}
