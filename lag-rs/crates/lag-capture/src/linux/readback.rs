//! Pictures from the card to memory without waiting for them: the counterpart of `bridge.rs`. A card needs a while to
//! hand a picture over, and waiting for it would stop the capture; so a few of them are on the way at the same time,
//! and each is taken when it has arrived.
use super::gl::{c, check, Device, Texture};
use std::{collections::VecDeque, ffi::c_void};

/// Pictures on the way at once.
const SLOTS: usize = 4;

struct Slot<T> {
    fence: *mut c_void,
    buffer: usize,
    bytes: usize,
    note: T,
}
/// `T` goes along with each picture: its time and whatever else its taker has to know.
pub struct Readback<T> {
    device: Device,
    frame: u32,
    buffers: [u32; SLOTS],
    room: [usize; SLOTS],
    way: VecDeque<Slot<T>>,
    next: usize,
}
// SAFETY: only names of things in the context, which is entered before each use.
unsafe impl<T: Send> Send for Readback<T> {}
impl<T> Readback<T> {
    pub fn new(device: &Device) -> Self {
        let (gl, _current) = (device.gl, device.enter());
        let (mut frame, mut buffers) = (0, [0; SLOTS]);
        // SAFETY: names for this struct's own objects.
        unsafe {
            (gl.glGenFramebuffers)(1, &mut frame);
            (gl.glGenBuffers)(SLOTS as i32, buffers.as_mut_ptr());
        }
        Self { device: device.clone(), frame, buffers, room: [0; SLOTS], way: VecDeque::new(), next: 0 }
    }
    pub fn has_room(&self) -> bool {
        self.way.len() < SLOTS
    }
    /// Sends a part of a picture (left, top, width, height) on its way, four bytes a pixel as they are. There must be
    /// room.
    pub fn send(&mut self, picture: &Texture, [x, y, w, h]: [u32; 4], note: T) -> Result<(), String> {
        let (gl, _current) = (self.device.gl, self.device.enter());
        let (buffer, bytes) = (self.next, w as usize * h as usize * 4);
        // SAFETY: the buffer has room for the whole part; the picture lives until the card has its commands.
        let fence = unsafe {
            (gl.glBindFramebuffer)(c::FRAMEBUFFER, self.frame);
            (gl.glFramebufferTexture2D)(c::FRAMEBUFFER, c::COLOR_ATTACHMENT0, c::TEXTURE_2D, picture.name, 0);
            (gl.glBindBuffer)(c::PIXEL_PACK_BUFFER, self.buffers[buffer]);
            if self.room[buffer] < bytes {
                (gl.glBufferData)(c::PIXEL_PACK_BUFFER, bytes as isize, std::ptr::null(), c::STREAM_READ);
                self.room[buffer] = bytes;
            }
            let (x, y, w, h) = (x as i32, y as i32, w as i32, h as i32);
            (gl.glReadPixels)(x, y, w, h, c::RGBA, c::UNSIGNED_BYTE, std::ptr::null_mut());
            (gl.glBindBuffer)(c::PIXEL_PACK_BUFFER, 0);
            (gl.glFramebufferTexture2D)(c::FRAMEBUFFER, c::COLOR_ATTACHMENT0, c::TEXTURE_2D, 0, 0);
            let fence = (gl.glFenceSync)(c::COMMANDS_COMPLETE, 0);
            (gl.glFlush)();
            fence
        };
        check(&self.device, "reading a frame")?;
        self.way.push_back(Slot { fence, buffer, bytes, note });
        self.next = (self.next + 1) % SLOTS;
        Ok(())
    }
    /// The oldest picture on the way, once it has arrived. None: nothing has (with `wait`: nothing is on the way).
    pub fn arrived<R>(&mut self, wait: bool, take: impl FnOnce(&[u8], T) -> R) -> Result<Option<R>, String> {
        let Some(slot) = self.way.front() else { return Ok(None) };
        let (gl, _current) = (self.device.gl, self.device.enter());
        const LONGEST: u64 = 2_000_000_000;
        // SAFETY: the fence is this slot's own.
        let state = unsafe { (gl.glClientWaitSync)(slot.fence, c::FLUSH_COMMANDS, if wait { LONGEST } else { 0 }) };
        if state == c::TIMEOUT_EXPIRED && !wait {
            return Ok(None);
        }
        let slot = self.way.pop_front().expect("looked at above");
        // SAFETY: the mapping holds `bytes` bytes and ends in this block.
        unsafe {
            (gl.glDeleteSync)(slot.fence);
            if state == c::TIMEOUT_EXPIRED || state == c::WAIT_FAILED {
                return Err("the card does not finish a frame".into());
            }
            (gl.glBindBuffer)(c::PIXEL_PACK_BUFFER, self.buffers[slot.buffer]);
            let data = (gl.glMapBufferRange)(c::PIXEL_PACK_BUFFER, 0, slot.bytes as isize, c::MAP_READ);
            let taken = (!data.is_null())
                .then(|| take(std::slice::from_raw_parts(data as *const u8, slot.bytes), slot.note));
            if taken.is_some() {
                (gl.glBindBuffer)(c::PIXEL_PACK_BUFFER, self.buffers[slot.buffer]);
                (gl.glUnmapBuffer)(c::PIXEL_PACK_BUFFER);
            }
            (gl.glBindBuffer)(c::PIXEL_PACK_BUFFER, 0);
            check(&self.device, "reading a frame back")?;
            taken.map(Some).ok_or_else(|| "a frame cannot be read back".into())
        }
    }
}
impl<T> Drop for Readback<T> {
    fn drop(&mut self) {
        let (gl, _current) = (self.device.gl, self.device.enter());
        // SAFETY: its own objects.
        unsafe {
            for slot in self.way.drain(..) {
                (gl.glDeleteSync)(slot.fence);
            }
            (gl.glDeleteBuffers)(SLOTS as i32, self.buffers.as_ptr());
            (gl.glDeleteFramebuffers)(1, &self.frame);
        }
    }
}
