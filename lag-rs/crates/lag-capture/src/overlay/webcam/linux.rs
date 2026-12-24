//! `webcam.rs` on Linux: Video4Linux, which every camera there speaks. Listing the cameras turns none of them on.
use super::{pick_mode, CameraMode, DeviceInfo};
use lag_ffi::ffmpeg as ff;
use std::{
    fs::File,
    io::{Error, ErrorKind, PipeWriter},
    os::{
        fd::{AsRawFd, RawFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};

/// Frames of a camera, four letters each, and what FFmpeg calls them; None = a picture has to be decoded.
const FORMATS: [(&[u8; 4], Option<ff::AVPixelFormat>); 5] = [
    (b"YUYV", Some(ff::AV_PIX_FMT_YUYV422)),
    (b"NV12", Some(ff::AV_PIX_FMT_NV12)),
    (b"UYVY", Some(ff::AV_PIX_FMT_UYVY422)),
    (b"YU12", Some(ff::AV_PIX_FMT_YUV420P)),
    (b"MJPG", None),
];
const VIDEO_CAPTURE: u32 = 1;
const MMAP: u32 = 1;
/// How many frames the driver may fill while one is read.
const BUFFERS: u32 = 4;

// ---- linux/videodev2.h; the sizes are part of the request's number
/// A structure of the kernel, as 32-bit words.
type Words<const N: usize> = [u32; N];
const fn request(way: u32, number: u32, size: usize) -> u64 {
    ((way << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | number) as u64
}
const READ: u32 = 2;
const WRITE: u32 = 1;
const BOTH: u32 = 3;
fn ask<const N: usize>(fd: RawFd, way: u32, number: u32, words: &mut Words<N>) -> std::io::Result<()> {
    // the kernel's structures that hold a pointer are aligned to eight bytes
    #[repr(C, align(8))]
    struct Aligned<const N: usize>(Words<N>);
    let mut held = Aligned(*words);
    loop {
        // SAFETY: the request names the size of exactly this structure.
        let done = unsafe { libc::ioctl(fd, request(way, number, N * 4) as _, &mut held.0) };
        if done >= 0 {
            *words = held.0;
            return Ok(());
        }
        let error = Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
fn switch(fd: RawFd, on: bool) -> std::io::Result<()> {
    ask(fd, WRITE, if on { 18 } else { 19 }, &mut [VIDEO_CAPTURE])
}

#[derive(Debug, Clone, Copy)]
struct Offer {
    format: u32,
    mode: CameraMode,
}
/// Everything the camera can send that Lag can read.
fn offers(fd: RawFd) -> Vec<Offer> {
    let mut all = Vec::new();
    for index in 0..64 {
        // v4l2_fmtdesc: index, type, flags, name[32], format
        let mut words = [0; 16];
        words[..2].copy_from_slice(&[index, VIDEO_CAPTURE]);
        if ask(fd, BOTH, 2, &mut words).is_err() {
            break;
        }
        let format = words[11];
        let Some((_, pixels)) = FORMATS.iter().find(|f| u32::from_le_bytes(*f.0) == format) else { continue };
        for (width, height) in sizes(fd, format) {
            let compressed = pixels.is_none();
            let of = |fps| Offer { format, mode: CameraMode { width, height, fps, compressed } };
            all.extend(rates(fd, format, width, height).into_iter().map(of));
        }
    }
    all
}
fn sizes(fd: RawFd, format: u32) -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    for index in 0..128 {
        // v4l2_frmsizeenum: index, format, kind, then one size or min/max/step of both sides
        let mut words = [0; 11];
        words[..2].copy_from_slice(&[index, format]);
        if ask(fd, BOTH, 74, &mut words).is_err() {
            break;
        }
        if words[2] == 1 {
            all.push((words[3], words[4]));
            continue;
        }
        let usual = [(640, 360), (640, 480), (1280, 720), (1920, 1080)];
        let fits = |(w, h): &(u32, u32)| (words[3]..=words[4]).contains(w) && (words[6]..=words[7]).contains(h);
        all.extend(usual.into_iter().filter(fits));
        break;
    }
    all
}
fn rates(fd: RawFd, format: u32, width: u32, height: u32) -> Vec<f64> {
    let mut all = Vec::new();
    for index in 0..64 {
        // v4l2_frmivalenum: index, format, width, height, kind, then the time of one frame as a fraction
        let mut words = [0; 13];
        words[..4].copy_from_slice(&[index, format, width, height]);
        if ask(fd, BOTH, 75, &mut words).is_err() {
            break;
        }
        if words[4] != 1 {
            all.extend([30., 60.]);
            break;
        }
        if words[5] > 0 {
            all.push(f64::from(words[6]) / f64::from(words[5]));
        }
    }
    if all.is_empty() {
        all.push(30.); // the driver does not say
    }
    all
}

fn open(path: &Path) -> std::io::Result<File> {
    File::options().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path)
}
/// The name of a camera, None for everything else that has a /dev/video.
fn camera_name(file: &File) -> Option<String> {
    // v4l2_capability: driver[16], name[32], bus[32], version, abilities, abilities of this device
    let mut words = [0; 26];
    ask(file.as_raw_fd(), READ, 0, &mut words).ok()?;
    if words[22] & VIDEO_CAPTURE == 0 || offers(file.as_raw_fd()).is_empty() {
        return None;
    }
    let name: Vec<u8> = words[4..12].iter().flat_map(|w| w.to_le_bytes()).take_while(|b| *b != 0).collect();
    Some(String::from_utf8_lossy(&name).into_owned())
}
fn cameras() -> Vec<(PathBuf, DeviceInfo)> {
    let number = |p: &Path| p.file_name()?.to_str()?.strip_prefix("video")?.parse::<u32>().ok();
    let files = std::fs::read_dir("/dev").into_iter().flatten().flatten().map(|e| e.path());
    let mut paths: Vec<_> = files.filter_map(|p| Some((number(&p)?, p))).collect();
    paths.sort();
    // the names that stay the same after a restart
    let links = std::fs::read_dir("/dev/v4l/by-id").into_iter().flatten().flatten().map(|e| e.path());
    let links: Vec<_> = links.filter_map(|l| Some((std::fs::canonicalize(&l).ok()?, l))).collect();
    let camera = |(_, path): (u32, PathBuf)| {
        let name = camera_name(&open(&path).ok()?)?;
        let id = links.iter().find(|l| l.0 == path).map_or(&path, |l| &l.1);
        let id = id.to_string_lossy().into_owned();
        Some((path, DeviceInfo { id, name }))
    };
    paths.into_iter().filter_map(camera).collect()
}

#[derive(Default)]
struct Slot {
    pixels: Vec<u8>,
    size: (u32, u32),
    seq: u64,
}
/// A camera that is on; off again when dropped.
pub struct WebcamCaptureSource {
    slot: Arc<Mutex<Slot>>,
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}
impl WebcamCaptureSource {
    pub fn list_devices() -> Vec<DeviceInfo> {
        cameras().into_iter().map(|c| c.1).collect()
    }
    /// `want` = (width, height, fps) of the settings; zeros = Auto. No `device_id`: the first camera.
    pub fn start(device_id: Option<&str>, want: (u32, u32, u32)) -> Result<Self, String> {
        let path = match device_id.filter(|id| !id.is_empty()) {
            Some(id) => PathBuf::from(id),
            None => cameras().into_iter().next().ok_or("no camera")?.0,
        };
        let file = open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = camera_name(&file).ok_or("not a camera")?;
        let offers = offers(file.as_raw_fd());
        let modes: Vec<_> = offers.iter().map(|o| o.mode).collect();
        let offer = offers[pick_mode(&modes, want).ok_or("the camera sends nothing Lag can read")?];
        let mut stream = Stream::start(file, offer).map_err(|e| format!("{name}: {e}"))?;
        let (width, height) = stream.reader.size;
        log::info!("[Webcam] streaming '{name}' {width}x{height}@{:.0}.", offer.mode.fps);
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (stopped, stop) = std::io::pipe().map_err(|e| e.to_string())?;
        let to = slot.clone();
        let run = move || {
            if let Err(e) = stream.run(&stopped, &to) {
                log::info!("[Webcam] the camera is gone: {e}");
            }
        };
        let thread = std::thread::Builder::new().name("LagCamera".into()).spawn(run).map_err(|e| e.to_string())?;
        Ok(Self { slot, stop: Some(stop), thread: Some(thread) })
    }
    /// The size of a new frame, now in `output` as RGBA; None: nothing new since `last_seq`.
    pub fn try_copy_latest(&self, output: &mut Vec<u8>, last_seq: &mut u64) -> Option<(u32, u32)> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.seq == *last_seq {
            return None;
        }
        *last_seq = slot.seq;
        std::mem::swap(output, &mut slot.pixels);
        Some(slot.size)
    }
}
impl Drop for WebcamCaptureSource {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One of the driver's buffers.
struct Memory(*mut u8, usize);
// SAFETY: memory that is used by one thread at a time.
unsafe impl Send for Memory {}
impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: mapped with this length.
        unsafe { libc::munmap(self.0.cast(), self.1) };
    }
}
struct Stream {
    memory: Vec<Memory>,
    reader: Reader,
    file: File,
}
/// v4l2_buffer: index, type, bytes used, flags, field, time and time code, sequence, memory, offset, length.
fn buffer(index: u32) -> Words<22> {
    let mut words = [0; 22];
    (words[0], words[1], words[15]) = (index, VIDEO_CAPTURE, MMAP);
    words
}
impl Stream {
    fn start(file: File, offer: Offer) -> Result<Self, String> {
        let fd = file.as_raw_fd();
        let text = |e: Error| e.to_string();
        // v4l2_format: type, (gap), width, height, format, field, bytes per line
        let mut format = [0; 52];
        format[0] = VIDEO_CAPTURE;
        format[2..5].copy_from_slice(&[offer.mode.width, offer.mode.height, offer.format]);
        ask(fd, BOTH, 5, &mut format).map_err(text)?;
        let (width, height, pitch) = (format[2], format[3], format[6]);
        // v4l2_streamparm: type, abilities, mode, the time of one frame. Some drivers have one rate only.
        let mut rate = [0; 51];
        rate[0] = VIDEO_CAPTURE;
        rate[3..5].copy_from_slice(&[1000, (offer.mode.fps * 1000.).round() as u32]);
        let _ = ask(fd, BOTH, 22, &mut rate);
        let mut wanted = [BUFFERS, VIDEO_CAPTURE, MMAP, 0, 0];
        ask(fd, BOTH, 8, &mut wanted).map_err(text)?;
        let mut memory = Vec::new();
        for index in 0..wanted[0] {
            let mut words = buffer(index);
            ask(fd, BOTH, 9, &mut words).map_err(text)?;
            let (offset, length) = (words[16], words[18] as usize);
            // SAFETY: the driver named this part of its memory; the result is checked.
            let at = unsafe {
                libc::mmap(ptr::null_mut(), length, libc::PROT_READ, libc::MAP_SHARED, fd, i64::from(offset))
            };
            if at == libc::MAP_FAILED {
                return Err(text(Error::last_os_error()));
            }
            memory.push(Memory(at.cast(), length));
            ask(fd, BOTH, 15, &mut buffer(index)).map_err(text)?;
        }
        let reader = Reader::new(format[4], (width, height), pitch)?;
        switch(fd, true).map_err(text)?;
        Ok(Self { memory, reader, file })
    }
    fn run(&mut self, stopped: &impl AsRawFd, to: &Mutex<Slot>) -> Result<(), String> {
        let fd = self.file.as_raw_fd();
        let mut pixels = Vec::new();
        loop {
            let wait = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut both = [wait(fd), wait(stopped.as_raw_fd())];
            // SAFETY: two valid entries whose files live longer than the call.
            unsafe { libc::poll(both.as_mut_ptr(), 2, -1) };
            if both[1].revents != 0 {
                return Ok(());
            }
            let mut words = buffer(0);
            match ask(fd, BOTH, 17, &mut words) {
                Err(e) if e.kind() == ErrorKind::WouldBlock && both[0].revents & libc::POLLERR == 0 => continue,
                Err(e) => return Err(e.to_string()),
                Ok(()) => {}
            }
            let (index, used, flags) = (words[0], words[2] as usize, words[3]);
            let memory = self.memory.get(index as usize).ok_or("a buffer that does not exist")?;
            // SAFETY: the driver leaves the buffer alone until it is given back below.
            let bytes = unsafe { std::slice::from_raw_parts(memory.0, used.min(memory.1)) };
            const SPOILT: u32 = 0x40;
            if flags & SPOILT == 0 && self.reader.read(bytes, &mut pixels) {
                let mut slot = to.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::swap(&mut slot.pixels, &mut pixels);
                (slot.size, slot.seq) = (self.reader.size, slot.seq + 1);
            }
            ask(fd, BOTH, 15, &mut buffer(index)).map_err(|e| e.to_string())?;
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        let _ = switch(self.file.as_raw_fd(), false);
    }
}

/// Turns the camera's frames into RGBA.
struct Reader {
    /// None: every frame is a JPEG picture.
    pixels: Option<ff::AVPixelFormat>,
    size: (u32, u32),
    pitch: usize,
    decoder: *mut ff::AVCodecContext,
    packet: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    scaler: *mut ff::SwsContext,
    scales: ff::AVPixelFormat,
}
// SAFETY: FFmpeg's objects belong to it alone and are used by one thread at a time.
unsafe impl Send for Reader {}
impl Reader {
    fn new(format: u32, size: (u32, u32), pitch: u32) -> Result<Self, String> {
        let known = FORMATS.iter().find(|f| u32::from_le_bytes(*f.0) == format).ok_or("another format than asked")?;
        let mut it = Self {
            pixels: known.1,
            size,
            pitch: pitch as usize,
            decoder: ptr::null_mut(),
            packet: ptr::null_mut(),
            frame: ptr::null_mut(),
            scaler: ptr::null_mut(),
            scales: ff::AV_PIX_FMT_NONE,
        };
        if it.pixels.is_none() {
            // SAFETY: everything made here is checked and freed by `drop`.
            unsafe {
                let codec = ff::avcodec_find_decoder(ff::AV_CODEC_ID_MJPEG);
                it.decoder = if codec.is_null() { ptr::null_mut() } else { ff::avcodec_alloc_context3(codec) };
                (it.packet, it.frame) = (ff::av_packet_alloc(), ff::av_frame_alloc());
                if it.decoder.is_null() || it.packet.is_null() || it.frame.is_null() {
                    return Err("no JPEG decoder".into());
                }
                if ff::avcodec_open2(it.decoder, codec, ptr::null_mut()) < 0 {
                    return Err("the JPEG decoder does not start".into());
                }
            }
        }
        Ok(it)
    }
    /// False: the frame is broken or shorter than it should be, `to` stays as it is.
    fn read(&mut self, bytes: &[u8], to: &mut Vec<u8>) -> bool {
        let Some(pixels) = self.pixels else { return self.decode(bytes, to) };
        let (height, pitch) = (self.size.1 as usize, self.pitch);
        let (length, planes) = match pixels {
            ff::AV_PIX_FMT_NV12 => (pitch * height * 3 / 2, vec![(0, pitch), (pitch * height, pitch)]),
            ff::AV_PIX_FMT_YUV420P => {
                let (all, half) = (pitch * height, pitch / 2);
                (all * 3 / 2, vec![(0, pitch), (all, half), (all + half * (height / 2), half)])
            }
            _ => (pitch * height, vec![(0, pitch)]),
        };
        if bytes.len() < length {
            return false;
        }
        let mut data = [ptr::null(); 4];
        let mut lines = [0; 4];
        for (i, (offset, line)) in planes.into_iter().enumerate() {
            (data[i], lines[i]) = (bytes[offset..].as_ptr(), line as i32);
        }
        // SAFETY: the planes lie inside `bytes`, checked above.
        unsafe { self.scale(pixels, self.size, data, lines, to) }
    }
    fn decode(&mut self, bytes: &[u8], to: &mut Vec<u8>) -> bool {
        // SAFETY: the objects were made in `new`; the packet has the length that is copied into it.
        unsafe {
            if ff::av_new_packet(self.packet, bytes.len() as i32) < 0 {
                return false;
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), (*self.packet).data, bytes.len());
            let sent = ff::avcodec_send_packet(self.decoder, self.packet);
            ff::av_packet_unref(self.packet);
            if sent < 0 || ff::avcodec_receive_frame(self.decoder, self.frame) < 0 {
                return false;
            }
            let f = &*self.frame;
            let size = (f.width as u32, f.height as u32);
            let data = std::array::from_fn(|i| f.data[i].cast_const());
            let lines = std::array::from_fn(|i| f.linesize[i]);
            let done = self.scale(f.format, size, data, lines, to);
            ff::av_frame_unref(self.frame);
            done
        }
    }
    /// # Safety
    /// `data` and `lines` describe a whole picture of this format and size.
    unsafe fn scale(
        &mut self,
        format: ff::AVPixelFormat,
        size: (u32, u32),
        data: [*const u8; 4],
        lines: [i32; 4],
        to: &mut Vec<u8>,
    ) -> bool {
        let (w, h) = (size.0 as i32, size.1 as i32);
        if self.scaler.is_null() || self.scales != format || self.size != size {
            ff::sws_freeContext(self.scaler);
            let (none, flags) = (ptr::null_mut(), ff::SWS_BILINEAR as i32);
            self.scaler = ff::sws_getContext(w, h, format, w, h, ff::AV_PIX_FMT_RGBA, flags, none, none, ptr::null());
            (self.scales, self.size) = (format, size);
        }
        if self.scaler.is_null() {
            return false;
        }
        to.resize(size.0 as usize * size.1 as usize * 4, 0);
        let (out, pitch) = ([to.as_mut_ptr(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()], [w * 4, 0, 0, 0]);
        ff::sws_scale(self.scaler, data.as_ptr(), lines.as_ptr(), 0, h, out.as_ptr(), pitch.as_ptr()) == h
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: each is this reader's own or null, which all of these take.
        unsafe {
            ff::sws_freeContext(self.scaler);
            ff::av_frame_free(&mut self.frame);
            ff::av_packet_free(&mut self.packet);
            ff::avcodec_free_context(&mut self.decoder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requests_are_the_kernels() {
        assert_eq!(request(READ, 0, 26 * 4), 0x8068_5600); // VIDIOC_QUERYCAP
        assert_eq!(request(BOTH, 5, 52 * 4), 0xC0D0_5605); // VIDIOC_S_FMT
        assert_eq!(request(BOTH, 17, 22 * 4), 0xC058_5611); // VIDIOC_DQBUF
        assert_eq!(request(WRITE, 18, 4), 0x4004_5612); // VIDIOC_STREAMON
    }
    #[test]
    fn frames_become_rgba() {
        let mut pixels = Vec::new();
        // white and black, then grey: brightness 235, 16 and 126 without colour; six bytes more than the row needs
        let mut yuyv = Reader::new(u32::from_le_bytes(*b"YUYV"), (2, 2), 10).unwrap();
        let bytes = [235, 128, 16, 128, 9, 9, 9, 9, 9, 9, 126, 128, 126, 128, 9, 9, 9, 9, 9, 9];
        assert!(yuyv.read(&bytes, &mut pixels));
        let near = |at: usize, value: i32| (i32::from(pixels[at * 4]) - value).abs() <= 2 && pixels[at * 4 + 3] == 255;
        assert!(near(0, 255) && near(1, 0) && near(2, 128) && near(3, 128), "{pixels:?}");
        assert!(!yuyv.read(&bytes[..12], &mut pixels), "a frame that was cut off");
    }
    #[test]
    fn pictures_are_decoded() {
        let picture = include_bytes!("../../../../lag-app/ui/theme/winter-backdrop.jpg");
        let mut jpeg = Reader::new(u32::from_le_bytes(*b"MJPG"), (640, 480), 0).unwrap();
        let mut pixels = Vec::new();
        assert!(!jpeg.read(&[1, 2, 3], &mut pixels), "no picture");
        for _ in 0..2 {
            assert!(jpeg.read(picture, &mut pixels));
            // the picture's own size counts, not the promised one
            assert!(jpeg.size.0 > 640);
            assert_eq!(pixels.len(), (jpeg.size.0 * jpeg.size.1 * 4) as usize);
        }
        assert!(pixels.chunks(4).any(|p| p[0] > 100) && pixels.chunks(4).all(|p| p[3] == 255));
    }
}
