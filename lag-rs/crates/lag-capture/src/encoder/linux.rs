//! Frames into the encoder on Linux:
//! * VAAPI (AMD, Intel) on the capturing card -> the shader draws straight into the encoder's own pictures;
//! * VAAPI on another card -> across, the way that suits this PC better (`ways.rs`);
//! * a driver that does not share its pictures, NVENC, x264 -> finished frames through memory (`linux/readback.rs`).
use super::ways::{pick, remember, Case, Traffic, Trial, Way, TRIAL, TRIAL_TIME};
use super::{Candidate, CodecTier};
use crate::linux::{
    convert::{unpack, Canvas, Converter, Planes, Rows},
    gl::{render_nodes, Plane, Texture, VENDOR_NVIDIA},
    readback::Readback,
};
use crate::{Device, Frame};
use lag_ffi::{av_err_string, ffmpeg as ff, AVERROR_EAGAIN, AVERROR_EOF};
use std::{
    collections::{hash_map::Entry, HashMap},
    ffi::CString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    time::{Duration, Instant},
};

/// In descending preference. VAAPI is what AMD's and Intel's drivers offer here; FFmpeg's AMF and QSV need
/// libraries that distributions do not carry.
pub(super) const CANDIDATES: &[Candidate] = &[
    ("av1_nvenc", ff::AV_CODEC_ID_AV1, CodecTier::Av1, "AV1 (NVIDIA)", true),
    ("av1_vaapi", ff::AV_CODEC_ID_AV1, CodecTier::Av1, "AV1 (VAAPI)", true),
    ("hevc_nvenc", ff::AV_CODEC_ID_HEVC, CodecTier::Hevc, "HEVC (NVIDIA)", true),
    ("hevc_vaapi", ff::AV_CODEC_ID_HEVC, CodecTier::Hevc, "HEVC (VAAPI)", true),
    ("h264_nvenc", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (NVIDIA)", true),
    ("h264_vaapi", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (VAAPI)", true),
    ("libx264", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (CPU / x264)", false),
];
/// The settings may come from Windows, where these two have encoders of their own.
pub(super) const AMD: &str = "vaapi";
pub(super) const INTEL: &str = "vaapi";

/// NVIDIA's cards only decode through VAAPI.
pub(super) fn is_vendor_matched(name: &str, vendor: u32) -> bool {
    match vendor {
        VENDOR_NVIDIA => name.contains("nvenc"),
        0 => false,
        _ => name.contains("vaapi"),
    }
}

/// Does a VAAPI encoder work on one of the cards? None: the common probe answers for the others.
pub(super) fn probe(name: &'static str) -> Option<bool> {
    name.contains("vaapi").then(|| render_nodes().into_iter().any(|node| works_on(name, node)))
}
/// Sixteen pictures have to come out (more than the driver queues). Opening proves nothing: a driver may offer a codec that the card then fails at,
/// and one of them never comes back from closing it, so the trial has a thread and a time limit of its own.
fn works_on(name: &'static str, node: PathBuf) -> bool {
    let (tell, answer) = std::sync::mpsc::channel();
    let trial = move || {
        // SAFETY: everything made here is this thread's.
        let encoded = unsafe { try_encoder(name, &node, &tell) };
        if let Err(e) = encoded {
            log::info!("[EncoderSelector] {name} on {}: {e}", node.display());
            let _ = tell.send(false);
        }
    };
    let started = std::thread::Builder::new().name("VaapiTrial".into()).spawn(trial);
    started.is_ok() && answer.recv_timeout(Duration::from_secs(4)).unwrap_or(false)
}
/// The driver and the libraries it brought stay loaded once they were used. They go with the last device, but leave
/// clean-up functions behind in every thread that encoded: the thread's end would then jump into memory that is gone.
fn keep_drivers() {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let paths = maps.lines().filter_map(|l| l.find('/').map(|at| &l[at..])).filter(|p| p.contains(".so"));
    for library in paths.collect::<std::collections::BTreeSet<_>>().into_iter().filter_map(|p| CString::new(p).ok()) {
        // SAFETY: only libraries that are loaded already are found; the extra reference is never given back.
        unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD | libc::RTLD_NODELETE) };
    }
}
unsafe fn try_encoder(name: &str, node: &Path, tell: &std::sync::mpsc::Sender<bool>) -> Result<(), String> {
    const SIZE: (i32, i32) = (1280, 720);
    let card = Vaapi::open(node, SIZE.0, SIZE.1, 16)?;
    let name = CString::new(name).expect("encoder name");
    let codec = ff::avcodec_find_encoder_by_name(name.as_ptr());
    let mut ctx = ff::avcodec_alloc_context3(codec);
    if codec.is_null() || ctx.is_null() {
        return Err("not in this FFmpeg".into());
    }
    (*ctx).width = SIZE.0;
    (*ctx).height = SIZE.1;
    (*ctx).time_base = ff::AVRational { num: 1, den: 60 };
    (*ctx).framerate = ff::AVRational { num: 60, den: 1 };
    (*ctx).pix_fmt = ff::AV_PIX_FMT_VAAPI;
    (*ctx).bit_rate = 4_000_000;
    (*ctx).max_b_frames = 0;
    (*ctx).hw_frames_ctx = ff::av_buffer_ref(card.frames);
    let (frame, packet) = (Scratch::new()?, ff::av_packet_alloc());
    let run = || -> Result<(), i32> {
        let ok = |r: i32| if r < 0 { Err(r) } else { Ok(()) };
        ok(ff::avcodec_open2(ctx, codec, ptr::null_mut()))?;
        const PICTURES: i64 = 16;
        let mut out = 0;
        for i in 0..=PICTURES {
            ff::av_frame_unref(frame.0);
            if i < PICTURES {
                ok(ff::av_hwframe_get_buffer(card.frames, frame.0, 0))?;
                (*frame.0).pts = i;
            }
            ok(ff::avcodec_send_frame(ctx, if i < PICTURES { frame.0 } else { ptr::null() }))?;
            loop {
                match ff::avcodec_receive_packet(ctx, packet) {
                    AVERROR_EAGAIN | AVERROR_EOF => break,
                    r => ok(r)?,
                }
                out += 1;
                ff::av_packet_unref(packet);
            }
        }
        if out == PICTURES {
            Ok(())
        } else {
            Err(AVERROR_EOF)
        }
    };
    let result = run();
    let _ = tell.send(result.is_ok()); // before closing, which may never end
    let mut packet = packet;
    ff::av_packet_free(&mut packet);
    ff::avcodec_free_context(&mut ctx);
    result.map_err(av_err_string)
}

// libavutil/hwcontext_drm.h
#[repr(C)]
struct DrmObject {
    fd: i32,
    size: usize,
    modifier: u64,
}
#[repr(C)]
struct DrmPlane {
    object: i32,
    offset: isize,
    pitch: isize,
}
#[repr(C)]
struct DrmLayer {
    format: u32,
    count: i32,
    planes: [DrmPlane; 4],
}
#[repr(C)]
struct DrmFrame {
    objects_count: i32,
    objects: [DrmObject; 4],
    layers_count: i32,
    layers: [DrmLayer; 4],
}

/// A card opened for VAAPI, with a pool of NV12 pictures.
struct Vaapi {
    device: *mut ff::AVBufferRef,
    frames: *mut ff::AVBufferRef,
}
impl Vaapi {
    unsafe fn open(node: &Path, width: i32, height: i32, pool: i32) -> Result<Self, String> {
        let path = CString::new(node.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let mut it = Self { device: ptr::null_mut(), frames: ptr::null_mut() };
        let vaapi = ff::AV_HWDEVICE_TYPE_VAAPI;
        let r = ff::av_hwdevice_ctx_create(&mut it.device, vaapi, path.as_ptr(), ptr::null_mut(), 0);
        if r < 0 {
            return Err(format!("VAAPI on {}: {}", node.display(), av_err_string(r)));
        }
        it.frames = ff::av_hwframe_ctx_alloc(it.device);
        if it.frames.is_null() {
            return Err("av_hwframe_ctx_alloc failed.".into());
        }
        let context = (*it.frames).data as *mut ff::AVHWFramesContext;
        (*context).format = ff::AV_PIX_FMT_VAAPI;
        (*context).sw_format = ff::AV_PIX_FMT_NV12;
        (*context).width = width;
        (*context).height = height;
        (*context).initial_pool_size = pool;
        let r = ff::av_hwframe_ctx_init(it.frames);
        if r < 0 {
            return Err(format!("VAAPI pictures: {}", av_err_string(r)));
        }
        Ok(it)
    }
}
impl Drop for Vaapi {
    fn drop(&mut self) {
        if !self.device.is_null() {
            keep_drivers();
        }
        // SAFETY: both references are this struct's own; null is fine.
        unsafe {
            ff::av_buffer_unref(&mut self.frames);
            ff::av_buffer_unref(&mut self.device);
        }
    }
}

/// A frame that is given back however the function ends.
struct Scratch(*mut ff::AVFrame);
impl Scratch {
    fn new() -> Result<Self, String> {
        // SAFETY: freed on drop.
        let frame = unsafe { ff::av_frame_alloc() };
        if frame.is_null() {
            return Err("av_frame_alloc failed".into());
        }
        Ok(Self(frame))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // SAFETY: allocated in `new`.
        unsafe { ff::av_frame_free(&mut self.0) };
    }
}

/// The encoder's pictures as the shader sees them, by their VAAPI number. The pool hands the same few around.
type Pictures = HashMap<usize, Planes>;

/// What travels with a picture through memory.
#[derive(Clone, Copy)]
struct Note {
    pts_us: i64,
    way: Way,
    /// Of a whole picture.
    size: (u32, u32),
    is_bgr: bool,
}

pub(super) struct Input {
    // dropped first: the pictures belong to the pool below
    /// VAAPI pictures of the encoding card that it can draw into.
    shared: Option<Pictures>,
    converter: Converter,
    vaapi: Option<Vaapi>,
    device: Device,
    /// On the way to another card, to NVENC or to the processor.
    under_way: Readback<Note>,
    /// Set when another card encodes and can convert as well: which way the pictures go is tried out.
    far: Option<Far>,
    width: i32,
    height: i32,
    fps: i32,
}
/// The converting done on the encoding card.
struct Far {
    converter: Converter,
    arrived: Option<Texture>,
    way: Way,
    /// The size of the screen's picture that `way` is for.
    size: (u32, u32),
    traffic: Traffic,
}
impl Input {
    pub fn new(
        device: &Device,
        encoder: &str,
        width: i32,
        height: i32,
        _picture: super::Picture,
        fps: i32,
    ) -> Result<Self, String> {
        let converter = Converter::new(device, width as u32, height as u32);
        let mut it = Self {
            shared: None,
            converter,
            vaapi: None,
            device: device.clone(),
            under_way: Readback::new(device),
            far: None,
            width,
            height,
            fps,
        };
        if !encoder.contains("vaapi") {
            return Ok(it);
        }
        // SAFETY: opening is all it does.
        let open = |node: &Path| unsafe { Vaapi::open(node, width, height, 16) };
        let coder = device.coder().clone();
        match open(&coder.render_node) {
            Ok(own) if is_vendor_matched(encoder, coder.vendor_id) || coder.vendor_id == 0 => {
                it.vaapi = Some(own);
                it.shared = match it.try_sharing(&coder) {
                    Ok(pictures) => Some(pictures),
                    Err(e) => {
                        log::info!("[VAAPI] the encoder's pictures cannot be drawn into, going through memory: {e}");
                        None
                    }
                };
                if it.shared.is_some() && !it.is_here() {
                    it.far = Some(Far {
                        converter: Converter::new(&coder, width as u32, height as u32),
                        arrived: None,
                        way: Way::Converted,
                        size: (0, 0),
                        traffic: Traffic::default(),
                    });
                }
            }
            own => {
                let others = render_nodes().into_iter().filter(|n| *n != coder.render_node);
                it.vaapi = Some(others.map(|n| open(&n)).find_map(Result::ok).map_or(own, Ok)?);
            }
        }
        Ok(it)
    }
    /// The capturing card encodes too.
    fn is_here(&self) -> bool {
        std::ptr::eq(self.device.coder(), &self.device)
    }
    /// One picture is tried out before the encoder counts on it.
    fn try_sharing(&self, coder: &Device) -> Result<Pictures, String> {
        let frame = Scratch::new()?;
        let mut pictures = Pictures::new();
        // SAFETY: a frame of the pool, given back at the end.
        unsafe {
            self.take(frame.0)?;
            pictures.insert((*frame.0).data[3] as usize, planes(coder, frame.0)?);
        }
        Ok(pictures)
    }
    unsafe fn take(&self, frame: *mut ff::AVFrame) -> Result<(), String> {
        match ff::av_hwframe_get_buffer(self.frames(), frame, 0) {
            r if r < 0 => Err(format!("get_buffer: {}", av_err_string(r))),
            _ => Ok(()),
        }
    }
    pub fn describe(&self) -> &'static str {
        match (&self.vaapi, &self.shared, &self.far) {
            (Some(_), _, Some(far)) if far.size == (0, 0) => "another card",
            (Some(_), _, Some(far)) => far.way.describe(),
            (Some(_), Some(_), None) => "VAAPI zero-copy",
            (Some(_), None, None) => "VAAPI through memory",
            _ => "system-memory feed",
        }
    }
    pub fn pix_fmt(&self) -> ff::AVPixelFormat {
        if self.vaapi.is_some() {
            ff::AV_PIX_FMT_VAAPI
        } else {
            ff::AV_PIX_FMT_NV12
        }
    }
    /// The pool of hardware frames, null for frames from memory.
    pub fn frames(&self) -> *mut ff::AVBufferRef {
        self.vaapi.as_ref().map_or(ptr::null_mut(), |v| v.frames)
    }
    /// Whether `start` can take a picture now; if not, one has to be taken out first (`next` with `wait`).
    pub fn has_room(&mut self, _: &Frame) -> bool {
        let room = self.under_way.has_room();
        if let (false, Some(far)) = (room, &mut self.far) {
            far.traffic.waited();
        }
        room
    }
    /// Converts a picture. true: it is in `frame` already; false: it comes out of `next` a little later.
    pub unsafe fn start(&mut self, picture: &Frame, frame: *mut ff::AVFrame, pts: i64) -> Result<bool, String> {
        if self.shared.is_some() && self.far.is_none() {
            ff::av_frame_unref(frame);
            self.take(frame)?;
            let (known, device) = (self.shared.as_mut().expect("looked at above"), &self.device);
            self.converter.convert_into(picture, picture_of(known, device, frame)?)?;
            return Ok(true);
        }
        let mut way = Way::Converted;
        if self.far.as_ref().is_some_and(|far| far.size != picture.shown()) {
            let case = self.case(picture);
            way = pick(case, |way| self.try_way(way, picture));
            let far = self.far.as_mut().expect("looked at above");
            (far.way, far.size, far.traffic) = (way, picture.shown(), Traffic::default());
        }
        let case = self.case(picture);
        if let Some(far) = &mut self.far {
            way = far.way;
            if far.traffic.sent() && way == Way::Whole {
                log::info!("[Crossing] the bus got busy: converted frames from here on.");
                far.way = Way::Converted;
                remember(case, far.way);
            }
        }
        self.send(picture, way, pts)?;
        Ok(false)
    }
    fn case(&self, picture: &Frame) -> Case {
        let names = (self.device.adapter_name.clone(), self.device.coder().adapter_name.clone());
        (names.0, names.1, picture.shown(), (self.width as u32, self.height as u32), 0, self.fps)
    }
    fn send(&mut self, picture: &Frame, way: Way, pts_us: i64) -> Result<(), String> {
        let note = Note { pts_us, way, size: picture.shown(), is_bgr: way == Way::Whole && picture.is_bgr() };
        match way {
            Way::Whole => self.under_way.send(picture, picture.shown_part(), note),
            Way::Converted => self.converter.send(picture, &mut self.under_way, note),
        }
    }
    /// As many pictures as fit into the time of a trial, one after the other.
    unsafe fn try_way(&mut self, way: Way, picture: &Frame) -> Result<Trial, String> {
        let before = std::mem::replace(&mut self.under_way, Readback::new(&self.device));
        let tried = (|| {
            let frame = Scratch::new()?;
            let (started, mut arrivals) = (Instant::now(), Vec::new());
            for i in 0..TRIAL {
                if !self.under_way.has_room() {
                    self.next(frame.0, true)?;
                    arrivals.push(Instant::now());
                }
                self.send(picture, way, i as i64)?;
                if started.elapsed() > TRIAL_TIME && arrivals.len() > 2 {
                    break;
                }
            }
            while self.next(frame.0, true)?.is_some() {
                arrivals.push(Instant::now());
            }
            let period = (arrivals[arrivals.len() - 1] - arrivals[0]).as_secs_f64() * 1000.
                / (arrivals.len() - 1).max(1) as f64;
            // one at a time: how long the capturing card has a single picture
            let mut costs = Vec::new();
            for i in 0..3 {
                let started = Instant::now();
                self.send(picture, way, i)?;
                self.under_way.arrived(true, |_, _| ())?;
                costs.push(started.elapsed().as_secs_f64() * 1000.);
            }
            costs.sort_by(f64::total_cmp);
            Ok(Trial { period, cost: costs[1] })
        })();
        self.under_way = before;
        tried
    }
    /// The next picture that has arrived, and its time.
    pub unsafe fn next(&mut self, frame: *mut ff::AVFrame, wait: bool) -> Result<Option<i64>, String> {
        ff::av_frame_unref(frame);
        let size = (self.width as u32, self.height as u32);
        let far = &mut self.far;
        let memory = Scratch::new()?;
        let got = self.under_way.arrived(wait, |sent, note: Note| {
            if note.way == Way::Converted {
                return into_memory(sent, size, memory.0).map(|()| note);
            }
            let far = far.as_mut().ok_or("a whole picture without a card for it")?;
            let coder = far.converter.device().clone();
            let fits = far.arrived.as_ref().is_some_and(|t| t.shown() == note.size);
            if !fits {
                far.arrived = Some(Texture::new(&coder, note.size.0, note.size.1)?);
            }
            let there = far.arrived.as_ref().expect("made above");
            there.upload(sent, note.size.0 as usize * 4, note.is_bgr).map(|()| note)
        })?;
        let Some(note) = got.transpose()? else { return Ok(None) };
        if self.vaapi.is_none() {
            ff::av_frame_move_ref(frame, memory.0);
            return Ok(Some(note.pts_us));
        }
        self.take(frame)?;
        match (&mut self.far, &mut self.shared) {
            (Some(far), Some(known)) if note.way == Way::Whole => {
                let coder = far.converter.device().clone();
                let there = far.arrived.as_ref().expect("uploaded above");
                far.converter.convert_into(there, picture_of(known, &coder, frame)?)?;
            }
            _ => match ff::av_hwframe_transfer_data(frame, memory.0, 0) {
                r if r < 0 => return Err(format!("to the card: {}", av_err_string(r))),
                _ => {}
            },
        }
        Ok(Some(note.pts_us))
    }
}
/// The planes of a frame of the pool, on the card that encodes.
unsafe fn picture_of<'a>(
    known: &'a mut Pictures,
    coder: &Device,
    frame: *mut ff::AVFrame,
) -> Result<&'a Planes, String> {
    match known.entry((*frame).data[3] as usize) {
        Entry::Occupied(it) => Ok(it.into_mut()),
        Entry::Vacant(new) => Ok(new.insert(planes(coder, frame)?)),
    }
}
/// A picture that `Converter::send` sent, as a frame in memory.
unsafe fn into_memory(sent: &[u8], (width, height): (u32, u32), frame: *mut ff::AVFrame) -> Result<(), String> {
    let f = &mut *frame;
    f.format = ff::AV_PIX_FMT_NV12;
    f.width = width as i32;
    f.height = height as i32;
    if ff::av_frame_get_buffer(frame, 32) < 0 {
        return Err("av_frame_get_buffer failed".into());
    }
    let rows = |i: usize| Rows { data: f.data[i], pitch: f.linesize[i] as usize };
    unpack(sent, (width, height), rows(0), rows(1));
    Ok(())
}

/// The two planes of an encoder's picture, shared with OpenGL. The driver keeps the memory for as long as the
/// textures live, the descriptors are closed with the mapping.
unsafe fn planes(device: &Device, frame: *mut ff::AVFrame) -> Result<Planes, String> {
    let mapped = Scratch::new()?;
    (*mapped.0).format = ff::AV_PIX_FMT_DRM_PRIME;
    let how = ff::AV_HWFRAME_MAP_WRITE | ff::AV_HWFRAME_MAP_DIRECT;
    let r = ff::av_hwframe_map(mapped.0, frame, how as i32);
    if r < 0 {
        return Err(format!("map: {}", av_err_string(r)));
    }
    let drm = &*((*mapped.0).data[0] as *const DrmFrame);
    if drm.layers_count != 2 || drm.layers[..2].iter().any(|l| l.count != 1) {
        return Err(format!("{} layers instead of luma and chroma", drm.layers_count));
    }
    let (w, h) = ((*frame).width as u32, (*frame).height as u32);
    let canvas = |layer: &DrmLayer, size| {
        let plane = &layer.planes[0];
        let object = &drm.objects[plane.object.clamp(0, 3) as usize];
        let shared = Plane { fd: object.fd, offset: plane.offset as u32, pitch: plane.pitch as u32 };
        Canvas::new(Texture::import(device, size, layer.format, object.modifier, &[shared])?)
    };
    Ok(Planes { luma: canvas(&drm.layers[0], (w, h))?, chroma: canvas(&drm.layers[1], (w / 2, h / 2))? })
}

#[cfg(test)]
mod tests {
    use super::super::{available, VideoEncoder};
    use super::*;
    use crate::linux::gl::tests::card;
    use lag_ffi::media::{EncodedPacket, StreamSpec};

    /// (width, height, luma + chroma at a point) of every decoded picture.
    unsafe fn decode(spec: &StreamSpec, packets: &[EncodedPacket], at: &[(usize, usize)]) -> Vec<Vec<[u8; 3]>> {
        let codec = ff::avcodec_find_decoder(spec.codec_id);
        let mut ctx = ff::avcodec_alloc_context3(codec);
        let padding = ff::AV_INPUT_BUFFER_PADDING_SIZE as usize;
        (*ctx).extradata = ff::av_mallocz(spec.extra_data.len() + padding).cast();
        ptr::copy_nonoverlapping(spec.extra_data.as_ptr(), (*ctx).extradata, spec.extra_data.len());
        (*ctx).extradata_size = spec.extra_data.len() as i32;
        assert!(ff::avcodec_open2(ctx, codec, ptr::null_mut()) >= 0);
        let (frame, mut packet, mut seen) = (Scratch::new().unwrap(), ff::av_packet_alloc(), Vec::new());
        for p in packets.iter().map(Some).chain([None]) {
            if let Some(p) = p {
                assert!(ff::av_new_packet(packet, p.data.len() as i32) >= 0);
                ptr::copy_nonoverlapping(p.data.as_ptr(), (*packet).data, p.data.len());
            }
            assert!(ff::avcodec_send_packet(ctx, if p.is_some() { packet } else { ptr::null() }) >= 0);
            ff::av_packet_unref(packet);
            while ff::avcodec_receive_frame(ctx, frame.0) >= 0 {
                let f = &*frame.0;
                assert_eq!((f.width, f.height, f.format), (spec.width, spec.height, ff::AV_PIX_FMT_YUV420P));
                let get = |i: usize, x: usize, y: usize| *f.data[i].add(y * f.linesize[i] as usize + x);
                seen.push(
                    at.iter().map(|&(x, y)| [get(0, x, y), get(1, x / 2, y / 2), get(2, x / 2, y / 2)]).collect(),
                );
            }
        }
        ff::av_packet_free(&mut packet);
        ff::avcodec_free_context(&mut ctx);
        seen
    }

    /// Every encoder this PC has, from a picture on the card to a decoded clip: the colours, the order, the
    /// keyframes. One second at 60 fps, the bar moves with each frame.
    #[test]
    fn every_encoder_here_keeps_the_picture() {
        let Some(d) = card() else { return };
        check_encoders(d, None);
    }
    /// The same with the encoder on another card, once each way. A PC with one card plays both.
    #[test]
    fn another_card_gets_the_same_picture() {
        for way in [Way::Whole, Way::Converted] {
            let Some(d) = card() else { return };
            let coder = Device::new(-1).unwrap();
            check_encoders(d.with_coder(coder), Some(way));
        }
    }
    fn check_encoders(d: Device, way: Option<Way>) {
        assert!(available().iter().any(|e| e.ffmpeg_name == "libx264"));
        for (choice, kbps) in available().iter().flat_map(|c| [(c, 0), (c, 12_000)]) {
            let mut encoder = VideoEncoder::new(&d, choice.clone(), 640, 360, kbps, 4, 60, Default::default()).unwrap();
            let (w, h) = (1280u32, 720u32);
            let texture = Texture::new(&d, w, h).unwrap();
            if let Some(way) = way {
                if encoder.input.far.is_none() {
                    continue;
                }
                let tried = unsafe { encoder.input.try_way(way, &texture).unwrap() };
                eprintln!("{way:?}: {tried:?}");
                remember(encoder.input.case(&texture), way);
            }
            let mut packets = Vec::new();
            for i in 0..60u32 {
                let bar = i * 20;
                let row: Vec<u8> =
                    (0..w).flat_map(|x| if x < bar { [255, 255, 255, 0] } else { [255, 0, 0, 0] }).collect();
                let bottom: Vec<u8> = (0..w).flat_map(|_| [0, 0, 255, 0]).collect();
                texture.upload(&[row.repeat(360), bottom.repeat(360)].concat(), w as usize * 4, true).unwrap();
                packets.extend(encoder.encode(&texture, i as i64 * 16_667).unwrap());
            }
            packets.extend(encoder.flush());
            let (name, how) = (choice.ffmpeg_name, encoder.input.describe());
            let t = encoder.timings;
            let per = |us: i64| us as f64 / 1000. / t.frames as f64;
            eprintln!("{name} {kbps}: {how}, convert {:.2} ms, encode {:.2} ms", per(t.convert_us), per(t.encode_us));
            assert_eq!(packets.len(), 60, "{name}");
            assert!(packets[0].is_keyframe && packets.windows(2).all(|p| p[1].pts_us > p[0].pts_us), "{name}");
            let seen = unsafe { decode(&encoder.stream_spec(), &packets, &[(5, 20), (620, 20), (320, 340)]) };
            assert_eq!(seen.len(), 60, "{name}");
            let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6);
            const WHITE: [u8; 3] = [235, 128, 128];
            const BLUE: [u8; 3] = [32, 240, 118];
            const RED: [u8; 3] = [63, 102, 240];
            for (i, p) in seen.iter().enumerate() {
                let left = if i < 1 { BLUE } else { WHITE };
                assert!(near(p[0], left) && near(p[1], BLUE) && near(p[2], RED), "{name} {how}, frame {i}: {p:?}");
            }
        }
    }
}
