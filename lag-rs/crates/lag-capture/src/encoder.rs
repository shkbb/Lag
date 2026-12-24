//! Ports of `EncoderSelector.cs` and `NvencVfrEncoder.cs`: pick a working video encoder and run it
//! variable-frame-rate. How a captured frame gets into the encoder is the system's part (`encoder/windows.rs`:
//! D3D11, `encoder/linux.rs`: VAAPI); everything else is the same on both.
//!
//! Fixes vs C#:
//! * a conversion failure after `av_hwframe_get_buffer` returned without `av_frame_unref`, leaking one
//!   of the 16 pool slots each time (enough failures and the encoder runs out of surfaces); the frame is
//!   now always unreferenced;
//! * packets are produced into a reusable buffer and handed out as `Arc<[u8]>` (one copy, as before),
//!   via a returned Vec instead of a multicast event.

#[cfg(windows)]
mod crossing;
mod ways;
#[cfg_attr(windows, path = "encoder/windows.rs")]
#[cfg_attr(target_os = "linux", path = "encoder/linux.rs")]
mod os;

use crate::{Device, Frame};
use lag_ffi::ffmpeg as ff;
use lag_ffi::media::{EncodedPacket, Hdr10, StreamSpec};
use lag_ffi::{av_err_string, AVERROR_EAGAIN, AVERROR_EOF, AV_NOPTS_VALUE};
use os::{is_vendor_matched, Input, CANDIDATES};
use std::ffi::CString;
use std::ptr;
use std::sync::OnceLock;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CodecTier {
    Av1,
    Hevc,
    H264,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderChoice {
    pub ffmpeg_name: &'static str,
    pub codec_id: ff::AVCodecID,
    pub tier: CodecTier,
    pub friendly_name: &'static str,
    pub is_hardware: bool,
}

/// (FFmpeg's name, codec, tier, the name shown, hardware)
type Candidate = (&'static str, ff::AVCodecID, CodecTier, &'static str, bool);

/// Encoders that actually open on this machine (probed once, lazily).
pub fn available() -> &'static [EncoderChoice] {
    static AVAILABLE: OnceLock<Vec<EncoderChoice>> = OnceLock::new();
    AVAILABLE.get_or_init(|| {
        // C# probed on a dedicated MTA thread; drivers may require it for COM init.
        std::thread::Builder::new()
            .name("EncoderProbe".into())
            .spawn(probe)
            .and_then(|h| h.join().map_err(|_| std::io::Error::other("probe panicked")))
            .unwrap_or_default()
    })
}

fn probe() -> Vec<EncoderChoice> {
    let mut found = Vec::new();
    for &(name, id, tier, friendly, hw) in CANDIDATES {
        if can_open(name) {
            log::info!("[EncoderSelector] Usable: {friendly} ({name})");
            found.push(EncoderChoice {
                ffmpeg_name: name,
                codec_id: id,
                tier,
                friendly_name: friendly,
                is_hardware: hw,
            });
        }
    }
    if found.is_empty() {
        log::info!("[EncoderSelector] No usable video encoder found (not even libx264).");
    }
    found
}

fn can_open(name: &'static str) -> bool {
    if let Some(answer) = os::probe(name) {
        return answer;
    }
    let cname = CString::new(name).expect("encoder name");
    unsafe {
        let codec = ff::avcodec_find_encoder_by_name(cname.as_ptr());
        if codec.is_null() {
            return false;
        }
        let mut ctx = ff::avcodec_alloc_context3(codec);
        if ctx.is_null() {
            return false;
        }
        (*ctx).width = 1280;
        (*ctx).height = 720;
        (*ctx).time_base = ff::AVRational { num: 1, den: 1000 };
        (*ctx).framerate = ff::AVRational { num: 60, den: 1 };
        (*ctx).pix_fmt = ff::AV_PIX_FMT_NV12;
        (*ctx).bit_rate = 4_000_000;
        (*ctx).gop_size = 120;
        let ok = ff::avcodec_open2(ctx, codec, ptr::null_mut()) >= 0;
        ff::avcodec_free_context(&mut ctx);
        ok
    }
}

/// EncoderSelector.Select over an explicit list (testable without hardware).
pub fn select_from(avail: &[EncoderChoice], preference: Option<&str>) -> Option<EncoderChoice> {
    let first = avail.first()?.clone();
    let pref = preference.unwrap_or("").trim().to_lowercase();
    if matches!(pref.as_str(), "x264" | "libx264" | "cpu") {
        if let Some(c) = avail.iter().find(|c| c.ffmpeg_name == "libx264") {
            return Some(c.clone());
        }
    }
    let vendor = match pref.as_str() {
        "nvenc" => Some("nvenc"),
        "amf" => Some(os::AMD),
        "qsv" => Some(os::INTEL),
        "vaapi" => Some("vaapi"),
        _ => None,
    };
    if let Some(v) = vendor {
        if let Some(c) = avail.iter().find(|c| c.ffmpeg_name.contains(v) && c.tier == CodecTier::H264) {
            return Some(c.clone());
        }
        if let Some(c) = avail.iter().find(|c| c.ffmpeg_name.contains(v)) {
            return Some(c.clone());
        }
        log::info!("[EncoderSelector] backend '{v}' unavailable here; using best available.");
        return Some(first);
    }
    let wanted = match pref.as_str() {
        "av1" => Some(CodecTier::Av1),
        "hevc" | "h265" => Some(CodecTier::Hevc),
        "h264" | "avc" => Some(CodecTier::H264),
        _ => None,
    };
    if let Some(tier) = wanted {
        if let Some(c) = avail.iter().find(|c| c.tier == tier) {
            return Some(c.clone());
        }
        log::info!("[EncoderSelector] Preferred codec '{pref}' unavailable on this system; using best available.");
        return Some(first);
    }
    // AUTO: hardware H.264 (fastest encode, solid CBR); else the best that opened.
    avail.iter().find(|c| c.tier == CodecTier::H264 && c.is_hardware).cloned().or(Some(first))
}

/// Keep explicit CPU/backend requests. For a codec, prefer a matching
/// adapter within that tier. Auto prefers local hardware H.264.
pub fn select_for_adapter(
    avail: &[EncoderChoice],
    preference: Option<&str>,
    vendor: u32,
) -> Option<EncoderChoice> {
    let pref = preference.unwrap_or_default().trim().to_ascii_lowercase();
    let tier = match pref.as_str() {
        "" | "auto" | "h264" | "avc" => CodecTier::H264,
        "hevc" | "h265" => CodecTier::Hevc,
        "av1" => CodecTier::Av1,
        _ => return select_from(avail, preference),
    };
    let mut local = avail.iter().filter(|c| c.is_hardware && is_vendor_matched(c.ffmpeg_name, vendor));
    let same_codec = local.clone().find(|c| c.tier == tier);
    let auto = pref.is_empty() || pref == "auto";
    same_codec
        .or_else(|| if auto { local.next() } else { None })
        .cloned()
        .or_else(|| select_from(avail, preference))
}

/// The longest side an encoder takes: 4096 for H.264 on graphics cards, 8192 for HEVC and AV1.
fn longest_side(choice: &EncoderChoice) -> i32 {
    if choice.tier == CodecTier::H264 {
        4096
    } else {
        8192
    }
}
/// A picture too big for H.264 (very wide or several screens) is encoded in HEVC, where that is there and the user did
/// not ask for another codec.
pub(crate) fn for_size(
    choice: EncoderChoice,
    preference: Option<&str>,
    device: &Device,
    (w, h): (i32, i32),
) -> EncoderChoice {
    if w.max(h) <= longest_side(&choice) || !preference.unwrap_or_default().trim().is_empty() {
        return choice;
    }
    let larger = select_for_adapter(available(), Some("hevc"), device.coder().vendor_id);
    let larger = larger.filter(|c| c.is_hardware && c.tier == CodecTier::Hevc);
    larger.inspect(|c| log::info!("[EncoderSelector] {w}x{h} is too big for H.264: {}.", c.friendly_name)).unwrap_or(choice)
}
/// The encoder for an HDR clip: 10 bits need HEVC or AV1, on the same card. None: the user asked for a codec without
/// them, or there is no such encoder.
pub(crate) fn for_hdr(avail: &[EncoderChoice], choice: &EncoderChoice, preference: Option<&str>) -> Option<EncoderChoice> {
    let asked = preference.unwrap_or_default().trim().to_ascii_lowercase();
    if matches!(asked.as_str(), "h264" | "avc" | "x264" | "libx264" | "cpu") || !choice.is_hardware {
        return None;
    }
    if choice.tier != CodecTier::H264 {
        return Some(choice.clone());
    }
    let maker = |c: &EncoderChoice| c.ffmpeg_name.split_once('_').map(|(_, maker)| maker);
    let same = |tier| avail.iter().find(|c| c.is_hardware && c.tier == tier && maker(c) == maker(choice)).cloned();
    same(CodecTier::Hevc).or_else(|| same(CodecTier::Av1))
}
/// The size that this encoder takes, of the same shape.
pub(crate) fn within_limits(choice: &EncoderChoice, w: i32, h: i32) -> (i32, i32) {
    let longest = longest_side(choice);
    if w.max(h) <= longest {
        return (w, h);
    }
    let scale = longest as f64 / w.max(h) as f64;
    let fitted = |v: i32| (((v as f64 * scale) as i32) & !1).max(2);
    log::info!("[EncoderSelector] {w}x{h} is too big for {}: {}x{}.", choice.friendly_name, fitted(w), fitted(h));
    (fitted(w), fitted(h))
}

pub fn select(preference: Option<&str>) -> Option<EncoderChoice> {
    select_from(available(), preference)
}

/// What the clip becomes. Each captured picture shows by itself whether it comes from a screen in HDR mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    /// How bright the white of ordinary windows is on such a screen, in nits.
    pub white: f32,
    /// The clip is HDR too; otherwise the light of an HDR screen is bent into an ordinary clip.
    pub hdr: Option<Hdr10>,
}
impl Default for Picture {
    fn default() -> Self {
        Self { white: crate::hdr::USUAL_WHITE, hdr: None }
    }
}

const FORCED_KEYFRAME_US: i64 = 2_000_000;
pub const TIME_BASE_DEN: i32 = 1_000_000;
const QUALITY_X264: i32 = 21;
const QUALITY_QSV: i32 = 23;
const QUALITY_AMF: i32 = 23;
const QUALITY_VAAPI: i32 = 22;
const QP_NVENC_H264: i32 = 20;
const QP_NVENC_HEVC: i32 = 22;

/// Per-frame stage timings accumulated for the periodic capture log.
#[derive(Debug, Default, Clone, Copy)]
pub struct EncodeTimings {
    pub convert_us: i64,
    pub encode_us: i64,
    pub frames: i64,
}

pub struct VideoEncoder {
    choice: EncoderChoice,
    input: Input,
    picture: Picture,
    ctx: *mut ff::AVCodecContext,
    pkt: *mut ff::AVPacket,
    frame: *mut ff::AVFrame,
    width: i32,
    height: i32,
    fps_hint: i32,
    last_forced_kf_us: Option<i64>,
    pub timings: EncodeTimings,
}

// SAFETY: all FFmpeg objects are owned exclusively by this struct; the engine guards it with a mutex
// (C#'s `_opLock`) so encode/flush/drop never run concurrently.
unsafe impl Send for VideoEncoder {}

impl VideoEncoder {
    /// `bitrate_kbps <= 0` = "Auto" (constant quality). `preset` 1 = fastest .. 7 = slowest.
    pub fn new(
        device: &Device,
        choice: EncoderChoice,
        width: i32,
        height: i32,
        bitrate_kbps: i32,
        preset: i32,
        fps_hint: i32,
        picture: Picture,
    ) -> Result<Self, String> {
        let qsv_mode = choice.ffmpeg_name.contains("qsv");
        let (width, height) = (width & !1, height & !1);
        let input = Input::new(device, choice.ffmpeg_name, width, height, picture, fps_hint)?;
        log::info!(
            "[NvencVfrEncoder] {}: {} path (encoding GPU vendor 0x{:04X}).",
            choice.friendly_name,
            input.describe(),
            device.coder().vendor_id
        );
        let mut enc = Self {
            choice,
            input,
            picture,
            ctx: ptr::null_mut(),
            pkt: ptr::null_mut(),
            frame: ptr::null_mut(),
            width,
            height,
            fps_hint: if fps_hint > 0 { fps_hint } else { 120 },
            last_forced_kf_us: None,
            timings: EncodeTimings::default(),
        };
        // On error `enc` drops and frees whatever was allocated (C#: catch { Dispose(); throw; }).
        unsafe {
            enc.open(bitrate_kbps, preset, qsv_mode)?;
            enc.pkt = ff::av_packet_alloc();
            enc.frame = ff::av_frame_alloc();
            if enc.pkt.is_null() || enc.frame.is_null() {
                return Err("av_packet_alloc/av_frame_alloc failed".into());
            }
        }
        // some drivers take ten bits and quietly make eight of them
        if picture.hdr.is_some() && enc.choice.tier == CodecTier::Hevc && !is_main_10(&enc.stream_spec().extra_data) {
            return Err(format!("{} does not make 10 bits here", enc.choice.friendly_name));
        }
        Ok(enc)
    }

    pub fn picture(&self) -> Picture {
        self.picture
    }
    pub fn choice(&self) -> &EncoderChoice {
        &self.choice
    }
    pub fn width(&self) -> i32 {
        self.width
    }
    pub fn height(&self) -> i32 {
        self.height
    }
    pub fn fps_hint(&self) -> i32 {
        self.fps_hint
    }

    unsafe fn open(&mut self, bitrate_kbps: i32, preset: i32, qsv_mode: bool) -> Result<(), String> {
        let name = CString::new(self.choice.ffmpeg_name).expect("name");
        let codec = ff::avcodec_find_encoder_by_name(name.as_ptr());
        if codec.is_null() {
            return Err(format!("encoder {} vanished.", self.choice.ffmpeg_name));
        }
        self.ctx = ff::avcodec_alloc_context3(codec);
        if self.ctx.is_null() {
            return Err("avcodec_alloc_context3 failed".into());
        }
        let c = &mut *self.ctx;
        let auto_quality = bitrate_kbps <= 0;
        c.width = self.width;
        c.height = self.height;
        c.pix_fmt = self.input.pix_fmt();
        let hdr = self.picture.hdr.is_some();
        if hdr && self.choice.tier == CodecTier::Hevc {
            c.profile = ff::AV_PROFILE_HEVC_MAIN_10 as i32;
        }
        c.colorspace = if hdr { ff::AVCOL_SPC_BT2020_NCL } else { ff::AVCOL_SPC_BT709 };
        c.color_range = ff::AVCOL_RANGE_MPEG; // limited/tv, matches the converter
        c.color_primaries = if hdr { ff::AVCOL_PRI_BT2020 } else { ff::AVCOL_PRI_BT709 };
        c.color_trc = if hdr { ff::AVCOL_TRC_SMPTE2084 } else { ff::AVCOL_TRC_BT709 };
        c.time_base = ff::AVRational { num: 1, den: TIME_BASE_DEN };
        // Rate-control HINT only; timing stays VFR via per-frame microsecond PTS.
        let promised = promised_fps(self.choice.ffmpeg_name, self.fps_hint);
        c.framerate = ff::AVRational { num: promised, den: 1 };
        if auto_quality {
            c.bit_rate = 0;
            if qsv_mode {
                c.global_quality = QUALITY_QSV;
            } else if self.choice.ffmpeg_name.contains("vaapi") {
                c.global_quality = QUALITY_VAAPI;
            }
        } else {
            let bps = bitrate_kbps.max(1) as i64 * 1000;
            // the budget of a frame is the bit rate by the promised frames
            let bps = bps * i64::from(promised) / i64::from(self.fps_hint);
            c.bit_rate = bps;
            c.rc_max_rate = bps;
            c.rc_buffer_size = (bps * 2) as i32;
        }
        c.gop_size = 240;
        c.max_b_frames = 0;
        c.flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        if !self.input.frames().is_null() {
            c.hw_frames_ctx = ff::av_buffer_ref(self.input.frames());
        }
        self.apply_codec_options(preset, auto_quality);
        let r = ff::avcodec_open2(self.ctx, codec, ptr::null_mut());
        if r < 0 {
            return Err(format!("open {}: {}", self.choice.ffmpeg_name, av_err_string(r)));
        }
        let rc = if auto_quality { "Auto (constant-quality)".to_string() } else { format!("CBR {bitrate_kbps}kbps") };
        log::info!(
            "[NvencVfrEncoder] {} open @ {}x{}, {rc}, fpsHint={}, VFR.",
            self.choice.friendly_name,
            self.width,
            self.height,
            self.fps_hint
        );
        Ok(())
    }

    unsafe fn apply_codec_options(&mut self, preset: i32, auto_quality: bool) {
        let priv_data = (*self.ctx).priv_data;
        let opt = |k: &str, v: &str| {
            let (ck, cv) = (CString::new(k).unwrap(), CString::new(v).unwrap());
            let r = ff::av_opt_set(priv_data, ck.as_ptr(), cv.as_ptr(), 0);
            if r < 0 {
                log::info!("[NvencVfrEncoder] opt '{k}={v}' rejected: {}", av_err_string(r));
            }
        };
        let name = self.choice.ffmpeg_name;
        if name.contains("nvenc") {
            opt("preset", &format!("p{}", preset.clamp(1, 7)));
            opt("tune", "hq");
            if auto_quality {
                opt("rc", "constqp");
                opt("qp", &(if name.contains("hevc") { QP_NVENC_HEVC } else { QP_NVENC_H264 }).to_string());
            } else {
                opt("rc", "cbr");
                opt("multipass", "qres");
            }
            opt("rc-lookahead", "0");
            opt("spatial-aq", "1");
            opt("forced-idr", "1");
        } else if name.contains("amf") {
            opt("quality", "speed");
            if auto_quality {
                opt("rc", "cqp");
                opt("qp_i", &QUALITY_AMF.to_string());
                opt("qp_p", &QUALITY_AMF.to_string());
            } else {
                opt("rc", "vbr_peak");
            }
            opt("preanalysis", "false");
            opt("forced_idr", "1");
        } else if name.contains("qsv") {
            opt("preset", "veryfast");
            opt("forced_idr", "1");
        } else if name.contains("vaapi") {
            // the quality itself is `global_quality`
            opt("rc_mode", if auto_quality { "CQP" } else { "CBR" });
        } else if name == "libx264" {
            opt("preset", "veryfast");
            opt("tune", "zerolatency");
            if auto_quality {
                opt("crf", &QUALITY_X264.to_string());
            }
            opt("forced-idr", "1");
        }
    }

    /// Converts + submits one captured frame at `pts_us`; returns the packets that came out. An encoder on another
    /// card gets its frames a little later (`pump`).
    /// `Err` only for a failed submit (C# returned false); a conversion hiccup skips the frame.
    pub fn encode(&mut self, frame: &Frame, pts_us: i64) -> Result<Vec<EncodedPacket>, String> {
        let mut out = Vec::new();
        let t0 = Instant::now();
        while !self.input.has_room(frame) {
            let before = out.len();
            if !self.submit_arrived(true, &mut out)? && out.len() == before {
                log::info!("[NvencVfrEncoder] the encoder keeps every frame: one is left out.");
                return Ok(out);
            }
        }
        let t1 = Instant::now();
        let ready = unsafe { self.input.start(frame, self.frame, pts_us) };
        let t2 = Instant::now();
        match ready {
            Err(e) => {
                unsafe { ff::av_frame_unref(self.frame) }; // never leak a pool slot (C# bug)
                log::info!("[NvencVfrEncoder] Encode error: {e}");
                return Ok(out);
            }
            Ok(true) => self.submit(pts_us, &mut out)?,
            Ok(false) => while self.submit_arrived(false, &mut out)? {},
        }
        let t3 = Instant::now();
        self.timings.convert_us += (t2 - t1).as_micros() as i64;
        self.timings.encode_us += ((t1 - t0) + (t3 - t2)).as_micros() as i64;
        self.timings.frames += 1;
        Ok(out)
    }
    /// The packets of frames that were still on their way to the encoder. `wait`: of all of them.
    pub fn pump(&mut self, wait: bool) -> Vec<EncodedPacket> {
        let mut out = Vec::new();
        while self.submit_arrived(wait, &mut out).unwrap_or(false) {}
        out
    }
    fn submit_arrived(&mut self, wait: bool, out: &mut Vec<EncodedPacket>) -> Result<bool, String> {
        match unsafe { self.input.next(self.frame, wait) } {
            Ok(None) => Ok(false),
            Ok(Some(pts)) => self.submit(pts, out).map(|()| true),
            Err(e) => {
                log::info!("[NvencVfrEncoder] {e}");
                Ok(true) // that one is lost; the next ones may not be
            }
        }
    }
    /// The picture in `self.frame` goes to the encoder.
    fn submit(&mut self, pts_us: i64, out: &mut Vec<EncodedPacket>) -> Result<(), String> {
        unsafe {
            (*self.frame).pts = pts_us;
            (*self.frame).pict_type = ff::AV_PICTURE_TYPE_NONE;
            // VFR makes a frame-count GOP unbounded in TIME; force an IDR every 2 s of presentation time.
            match self.last_forced_kf_us {
                None => self.last_forced_kf_us = Some(pts_us), // frame 0 is an IDR already
                Some(last) if pts_us - last >= FORCED_KEYFRAME_US => {
                    (*self.frame).pict_type = ff::AV_PICTURE_TYPE_I;
                    self.last_forced_kf_us = Some(pts_us);
                }
                _ => {}
            }
            let sr = ff::avcodec_send_frame(self.ctx, self.frame);
            ff::av_frame_unref(self.frame);
            if sr < 0 && sr != AVERROR_EAGAIN {
                let msg = format!("[NvencVfrEncoder] send: {}", av_err_string(sr));
                log::info!("{msg}");
                return Err(msg);
            }
        }
        out.extend(self.drain_ready());
        Ok(())
    }

    fn drain_ready(&mut self) -> Vec<EncodedPacket> {
        let mut out = Vec::new();
        unsafe {
            loop {
                let rr = ff::avcodec_receive_packet(self.ctx, self.pkt);
                if rr == AVERROR_EAGAIN || rr == AVERROR_EOF {
                    break;
                }
                if rr < 0 {
                    log::info!("[NvencVfrEncoder] receive: {}", av_err_string(rr));
                    break;
                }
                let p = &*self.pkt;
                let data: std::sync::Arc<[u8]> = std::slice::from_raw_parts(p.data, p.size as usize).into();
                // nvenc flags only the FIRST IDR with AV_PKT_FLAG_KEY; detect periodic IDRs from the bitstream.
                let key =
                    (p.flags & ff::AV_PKT_FLAG_KEY as i32) != 0 || is_keyframe_bitstream(&data, self.choice.codec_id);
                let dts = if p.dts == AV_NOPTS_VALUE { p.pts } else { p.dts };
                out.push(EncodedPacket { data, pts_us: p.pts, dts_us: dts, is_keyframe: key });
                ff::av_packet_unref(self.pkt);
            }
        }
        out
    }

    pub fn stream_spec(&self) -> StreamSpec {
        let extra = unsafe {
            let c = &*self.ctx;
            if c.extradata.is_null() || c.extradata_size <= 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.extradata, c.extradata_size as usize).to_vec()
            }
        };
        StreamSpec {
            codec_id: self.choice.codec_id,
            is_video: true,
            width: self.width,
            height: self.height,
            sample_rate: 0,
            channels: 0,
            extra_data: extra,
            hdr: self.picture.hdr,
        }
    }

    /// Drains the encoder at end of stream.
    pub fn flush(&mut self) -> Vec<EncodedPacket> {
        let mut out = self.pump(true);
        unsafe { ff::avcodec_send_frame(self.ctx, ptr::null()) };
        out.extend(self.drain_ready());
        out
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        unsafe {
            if !self.pkt.is_null() {
                ff::av_packet_free(&mut self.pkt);
            }
            if !self.frame.is_null() {
                ff::av_frame_free(&mut self.frame);
            }
            if !self.ctx.is_null() {
                ff::avcodec_free_context(&mut self.ctx);
            }
        }
    }
}

/// The frame rate an encoder is told. AMD's sets its clock by it, and too low: at 60 frames of 3440x1440 a second it
/// managed 53, and with 120 promised all 60 with nobody waiting (examples/card_bench.rs).
fn promised_fps(encoder: &str, fps: i32) -> i32 {
    if encoder.contains("amf") {
        (fps * 2).max(120)
    } else {
        fps
    }
}
/// Whether a HEVC header (Annex B) promises ten bits: the profile of its sequence parameter set.
fn is_main_10(header: &[u8]) -> bool {
    const SEQUENCE: u8 = 33;
    let sets = header.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| &header[i + 3..]);
    sets.filter(|n| n.len() > 3 && n[0] >> 1 & 0x3f == SEQUENCE).any(|n| n[3] & 0x1f == ff::AV_PROFILE_HEVC_MAIN_10 as u8)
}

/// IDR detection straight from the H.264/HEVC bitstream (Annex-B or 4-byte length-prefixed).
pub fn is_keyframe_bitstream(d: &[u8], codec: ff::AVCodecID) -> bool {
    let h264 = codec == ff::AV_CODEC_ID_H264;
    let hevc = codec == ff::AV_CODEC_ID_HEVC;
    if (!h264 && !hevc) || d.len() < 5 {
        return false;
    }
    let is_key_nal = |hdr: u8| if h264 { hdr & 0x1F == 5 } else { (16..=21).contains(&((hdr >> 1) & 0x3F)) };
    let n = d.len();
    if d[0] == 0 && d[1] == 0 && (d[2] == 1 || (d[2] == 0 && d[3] == 1)) {
        let mut i = 0;
        while i + 4 < n {
            if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
                if is_key_nal(d[i + 3]) {
                    return true;
                }
                i += 3;
            } else {
                i += 1;
            }
        }
        return false;
    }
    let mut pos = 0;
    while pos + 5 <= n {
        let len = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]) as usize;
        if len == 0 || pos + 4 + len > n {
            break;
        }
        if is_key_nal(d[pos + 4]) {
            return true;
        }
        pos += 4 + len;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(name: &'static str, tier: CodecTier, hw: bool) -> EncoderChoice {
        EncoderChoice { ffmpeg_name: name, codec_id: ff::AV_CODEC_ID_H264, tier, friendly_name: name, is_hardware: hw }
    }

    #[cfg(windows)]
    #[test]
    fn adapter_selection_respects_explicit_choices() {
        let avail = [
            choice("hevc_nvenc", CodecTier::Hevc, true),
            choice("h264_nvenc", CodecTier::H264, true),
            choice("h264_amf", CodecTier::H264, true),
            choice("libx264", CodecTier::H264, false),
        ];
        let pick = |pref| select_for_adapter(&avail, pref, crate::d3d::VENDOR_AMD).unwrap().ffmpeg_name;
        assert_eq!(pick(None), "h264_amf");
        assert_eq!(pick(Some("H264")), "h264_amf");
        assert_eq!(pick(Some("hevc")), "hevc_nvenc");
        assert_eq!(pick(Some("cpu")), "libx264");
        assert_eq!(pick(Some("nvenc")), "h264_nvenc");
        assert_eq!(select_for_adapter(&avail, None, crate::d3d::VENDOR_NVIDIA).unwrap().ffmpeg_name, "h264_nvenc");
        assert!(select_for_adapter(&[], None, crate::d3d::VENDOR_AMD).is_none());
    }

    #[test]
    fn only_amd_is_promised_more_frames() {
        assert_eq!([30, 60, 144].map(|fps| promised_fps("h264_amf", fps)), [120, 120, 288]);
        assert_eq!(promised_fps("h264_nvenc", 60), 60);
    }

    #[test]
    fn hdr_takes_a_codec_with_ten_bits() {
        let avail = [
            choice("av1_nvenc", CodecTier::Av1, true),
            choice("hevc_nvenc", CodecTier::Hevc, true),
            choice("h264_nvenc", CodecTier::H264, true),
            choice("h264_amf", CodecTier::H264, true),
            choice("libx264", CodecTier::H264, false),
        ];
        let pick = |i: usize, asked| for_hdr(&avail, &avail[i], asked).map(|c| c.ffmpeg_name);
        assert_eq!(pick(2, None), Some("hevc_nvenc"));
        assert_eq!(pick(2, Some("nvenc")), Some("hevc_nvenc"));
        assert_eq!(pick(0, Some("av1")), Some("av1_nvenc"));
        assert_eq!(pick(2, Some("H264")), None, "the user's codec has none");
        assert_eq!(pick(3, None), None, "the other card's encoder is not taken");
        assert_eq!(pick(4, None), None);
        // VPS, then a sequence parameter set of Main 10, then of Main
        assert!(is_main_10(&[0, 0, 0, 1, 0x40, 1, 9, 2, 0, 0, 0, 1, 0x42, 1, 1, 2, 0x20]));
        assert!(!is_main_10(&[0, 0, 0, 1, 0x40, 1, 9, 2, 0, 0, 0, 1, 0x42, 1, 1, 1, 0x20]));
    }

    #[test]
    fn a_picture_too_big_for_the_codec_is_made_smaller() {
        let h264 = choice("h264_nvenc", CodecTier::H264, true);
        let hevc = choice("hevc_nvenc", CodecTier::Hevc, true);
        assert_eq!(within_limits(&h264, 3840, 2160), (3840, 2160));
        assert_eq!(within_limits(&h264, 5120, 1440), (4096, 1152));
        assert_eq!(within_limits(&hevc, 7280, 1440), (7280, 1440));
        assert_eq!(within_limits(&hevc, 1000, 16384), (500, 8192));
    }

    #[test]
    fn selection_rules_match_csharp() {
        let avail = vec![
            choice("hevc_nvenc", CodecTier::Hevc, true),
            choice("h264_nvenc", CodecTier::H264, true),
            choice("libx264", CodecTier::H264, false),
        ];
        let pick = |p: Option<&str>| select_from(&avail, p).unwrap().ffmpeg_name;
        assert_eq!(pick(None), "h264_nvenc"); // auto -> hardware H.264
        assert_eq!(pick(Some("")), "h264_nvenc");
        assert_eq!(pick(Some("HEVC")), "hevc_nvenc");
        assert_eq!(pick(Some("h265")), "hevc_nvenc");
        assert_eq!(pick(Some("cpu")), "libx264");
        assert_eq!(pick(Some("nvenc")), "h264_nvenc");
        assert_eq!(pick(Some("amf")), "hevc_nvenc"); // vendor missing -> best available
        assert_eq!(pick(Some("av1")), "hevc_nvenc"); // tier missing -> best available
        assert!(select_from(&[], None).is_none());
    }

    #[test]
    fn keyframe_detection() {
        // Annex-B H.264 IDR (nal type 5) after SPS/PPS.
        let annexb = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9, 9];
        assert!(is_keyframe_bitstream(&annexb, ff::AV_CODEC_ID_H264));
        let p_frame = [0, 0, 0, 1, 0x41, 1, 2, 3, 4];
        assert!(!is_keyframe_bitstream(&p_frame, ff::AV_CODEC_ID_H264));
        // Length-prefixed HEVC IDR_W_RADL (type 19 -> header byte 19<<1 = 0x26).
        let hevc = [0, 0, 0, 3, 0x26, 1, 0xAA];
        assert!(is_keyframe_bitstream(&hevc, ff::AV_CODEC_ID_HEVC));
        assert!(!is_keyframe_bitstream(&hevc, ff::AV_CODEC_ID_AV1));
    }
}
