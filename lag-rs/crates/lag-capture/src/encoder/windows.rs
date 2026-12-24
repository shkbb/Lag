//! Frames into the encoder on Windows:
//! * NVENC/AMF on the card that captures -> D3D11 hwframe pool, zero-copy (`AV_PIX_FMT_D3D11`);
//! * NVENC/AMF on another card -> across, the way that suits this PC better (`crossing.rs`);
//! * Intel QSV (it opens its own MFX session), x264 -> finished frames through memory (`bridge.rs`).
use super::crossing::{Crossing, Route};
use super::ways::Way;
use super::{Candidate, CodecTier, Picture};
use crate::bridge::Bridge;
use crate::convert::Bgra2Nv12Converter;
use crate::d3d::{D3D11Context, VENDOR_AMD, VENDOR_INTEL, VENDOR_NVIDIA};
use crate::shade::{format_of, size_of_texture, Area, Planes, Shader, HDR_FORMAT};
use lag_ffi::d3d11va::{AVD3D11VADeviceContext, AVD3D11VAFramesContext};
use lag_ffi::{av_err_string, ffmpeg as ff};
use std::{ffi::c_void, ptr};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
};

/// Candidates in descending preference (EncoderSelector.cs Candidates).
pub(super) const CANDIDATES: &[Candidate] = &[
    ("av1_nvenc", ff::AV_CODEC_ID_AV1, CodecTier::Av1, "AV1 (NVIDIA)", true),
    ("av1_amf", ff::AV_CODEC_ID_AV1, CodecTier::Av1, "AV1 (AMD)", true),
    ("av1_qsv", ff::AV_CODEC_ID_AV1, CodecTier::Av1, "AV1 (Intel)", true),
    ("hevc_nvenc", ff::AV_CODEC_ID_HEVC, CodecTier::Hevc, "HEVC (NVIDIA)", true),
    ("hevc_amf", ff::AV_CODEC_ID_HEVC, CodecTier::Hevc, "HEVC (AMD)", true),
    ("hevc_qsv", ff::AV_CODEC_ID_HEVC, CodecTier::Hevc, "HEVC (Intel)", true),
    ("h264_nvenc", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (NVIDIA)", true),
    ("h264_amf", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (AMD)", true),
    ("h264_qsv", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (Intel)", true),
    ("libx264", ff::AV_CODEC_ID_H264, CodecTier::H264, "H.264 (CPU / x264)", false),
];

pub(super) const AMD: &str = "amf";
pub(super) const INTEL: &str = "qsv";

pub(super) fn is_vendor_matched(name: &str, vendor: u32) -> bool {
    (name.contains("nvenc") && vendor == VENDOR_NVIDIA)
        || (name.contains("amf") && vendor == VENDOR_AMD)
        || (name.contains("qsv") && vendor == VENDOR_INTEL)
}

/// Every encoder here opens with NV12 frames from memory: the common probe does.
pub(super) fn probe(_name: &str) -> Option<bool> {
    None
}

/// Makes the encoder's picture out of a captured one, on one card.
pub(super) struct Maker {
    card: D3D11Context,
    size: (u32, u32),
    picture: Picture,
    /// Lag's shaders. Measured (examples/convert_bench.rs): on a card inside the processor they take 1.6 to 3.4 times
    /// less than the driver's converter and are closer to the original; on a fast card both take next to nothing.
    own: Option<(Shader, Planes)>,
    /// The driver's converter, for ordinary pictures: where the shaders do not work.
    video: Option<Bgra2Nv12Converter>,
}
impl Maker {
    pub fn new(card: &D3D11Context, size: (u32, u32), picture: Picture) -> Self {
        Self { card: card.clone(), size, picture, own: None, video: None }
    }
    /// The finished picture; the next one is drawn over it. `from` can be read by shaders.
    pub fn make(&mut self, from: &ID3D11Texture2D) -> Result<&ID3D11Texture2D, String> {
        if self.video.is_none() {
            match self.draw(from) {
                Ok(()) => return Ok(&self.own.as_ref().expect("just drawn on").1.texture),
                Err(e) if self.picture.hdr.is_some() || format_of(from) == HDR_FORMAT => return Err(e.message()),
                Err(e) => log::warn!("[convert] shaders: {}; the driver's converter takes over", e.message()),
            }
            let (w, h) = self.size;
            self.video = Some(Bgra2Nv12Converter::new(&self.card, w, h).map_err(|e| e.message())?);
        }
        self.video.as_mut().expect("made above").convert(from).map_err(|e| e.message())
    }
    fn draw(&mut self, from: &ID3D11Texture2D) -> windows::core::Result<()> {
        let (w, h) = self.size;
        let hdr = self.picture.hdr.is_some();
        if self.own.is_none() {
            self.own = Some((Shader::new(&self.card)?, Planes::new(&self.card, w, h, hdr)?));
        }
        let (shader, planes) = self.own.as_ref().expect("made above");
        let (fw, fh) = size_of_texture(from);
        shader.onto_planes(from, self.picture.white, planes, fit(fw, fh, w, h), hdr)
    }
}

/// How pictures get to the encoder.
enum Feed {
    /// It is on the capturing card.
    Here(Maker),
    /// It is on another card.
    There(Box<Crossing>),
    /// It reads them from memory.
    Memory(Maker, Bridge),
}

pub(super) struct Input {
    feed: Feed,
    device: *mut ff::AVBufferRef,
    frames: *mut ff::AVBufferRef,
    /// Of the card with the pool.
    context: ID3D11DeviceContext,
    hdr: bool,
    width: i32,
    height: i32,
}
impl Input {
    pub fn new(
        d3d: &D3D11Context,
        encoder: &str,
        width: i32,
        height: i32,
        picture: Picture,
        fps: i32,
    ) -> Result<Self, String> {
        let coder = d3d.coder();
        let matched = is_vendor_matched(encoder, coder.vendor_id) && !encoder.contains("qsv");
        let size = (width as u32, height as u32);
        let feed = if !matched {
            let bridge = Bridge::new(d3d, width, height, picture.hdr.is_some()).map_err(|e| e.message())?;
            Feed::Memory(Maker::new(d3d, size, picture), bridge)
        } else if std::ptr::eq(coder, d3d) {
            Feed::Here(Maker::new(d3d, size, picture))
        } else {
            Feed::There(Box::new(Crossing::new(Route { from: d3d.clone(), to: coder.clone(), size, picture, fps })))
        };
        let (device, frames) = (ptr::null_mut(), ptr::null_mut());
        let mut it = Self { feed, device, frames, context: coder.context.clone(), hdr: picture.hdr.is_some(), width, height };
        if matched {
            unsafe {
                it.open_device(coder)?;
                it.open_pool()?;
            }
        }
        Ok(it)
    }
    pub fn describe(&self) -> &'static str {
        match &self.feed {
            Feed::Here(_) => "D3D11 zero-copy",
            Feed::There(crossing) => crossing.way().map_or("another card", Way::describe),
            Feed::Memory(..) => "system-memory feed",
        }
    }
    pub fn pix_fmt(&self) -> ff::AVPixelFormat {
        match (&self.feed, self.hdr) {
            (Feed::Memory(..), true) => ff::AV_PIX_FMT_P010LE,
            (Feed::Memory(..), false) => ff::AV_PIX_FMT_NV12,
            _ => ff::AV_PIX_FMT_D3D11,
        }
    }
    /// The pool of hardware frames, null for frames from memory.
    pub fn frames(&self) -> *mut ff::AVBufferRef {
        self.frames
    }
    /// Whether `start` can take this picture now; if not, one has to be taken out first (`next` with `wait`).
    pub fn has_room(&mut self, picture: &ID3D11Texture2D) -> bool {
        match &mut self.feed {
            Feed::Here(_) => true,
            Feed::There(crossing) => crossing.has_room(picture),
            Feed::Memory(_, bridge) => bridge.has_room(),
        }
    }
    /// Converts a picture. true: it is in `frame` already; false: it comes out of `next` a little later.
    pub unsafe fn start(&mut self, from: &ID3D11Texture2D, frame: *mut ff::AVFrame, pts: i64) -> Result<bool, String> {
        match &mut self.feed {
            Feed::Here(maker) => {
                into_pool(self.frames, &self.context, maker.make(from)?, frame)?;
                return Ok(true);
            }
            Feed::There(crossing) => crossing.send(from, pts)?,
            Feed::Memory(maker, bridge) => bridge.send(maker.make(from)?, pts),
        }
        Ok(false)
    }
    /// The next picture that has arrived, and its time.
    pub unsafe fn next(&mut self, frame: *mut ff::AVFrame, wait: bool) -> Result<Option<i64>, String> {
        match &mut self.feed {
            Feed::Here(_) => Ok(None),
            Feed::There(crossing) => {
                let Some((picture, pts)) = crossing.arrived(wait)? else { return Ok(None) };
                into_pool(self.frames, &self.context, picture, frame)?;
                Ok(Some(pts))
            }
            Feed::Memory(_, bridge) => bridge.take(frame, wait),
        }
    }

    unsafe fn open_device(&mut self, d3d: &D3D11Context) -> Result<(), String> {
        self.device = ff::av_hwdevice_ctx_alloc(ff::AV_HWDEVICE_TYPE_D3D11VA);
        if self.device.is_null() {
            return Err("av_hwdevice_ctx_alloc failed.".into());
        }
        let dev_ctx = (*self.device).data as *mut ff::AVHWDeviceContext;
        let d3d_ctx = (*dev_ctx).hwctx as *mut AVD3D11VADeviceContext;
        // FFmpeg releases both on teardown, so hand it an owned (AddRef'd) reference of each.
        (*d3d_ctx).device = d3d.device.clone().into_raw();
        // Share OUR immediate context explicitly: ffmpeg's work runs GPU-ordered with the converter.
        (*d3d_ctx).device_context = d3d.context.clone().into_raw();
        let r = ff::av_hwdevice_ctx_init(self.device);
        if r < 0 {
            return Err(format!("hwdevice init: {}", av_err_string(r)));
        }
        Ok(())
    }
    unsafe fn open_pool(&mut self) -> Result<(), String> {
        self.frames = ff::av_hwframe_ctx_alloc(self.device);
        if self.frames.is_null() {
            return Err("av_hwframe_ctx_alloc failed.".into());
        }
        let fc = (*self.frames).data as *mut ff::AVHWFramesContext;
        (*fc).format = ff::AV_PIX_FMT_D3D11;
        (*fc).sw_format = if self.hdr { ff::AV_PIX_FMT_P010LE } else { ff::AV_PIX_FMT_NV12 };
        (*fc).width = self.width;
        (*fc).height = self.height;
        (*fc).initial_pool_size = 16;
        let d3d_frames = (*fc).hwctx as *mut AVD3D11VAFramesContext;
        (*d3d_frames).BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let r = ff::av_hwframe_ctx_init(self.frames);
        if r < 0 {
            return Err(format!("hwframes init: {}", av_err_string(r)));
        }
        Ok(())
    }
}
/// Copies a finished picture into a fresh frame of the encoder's pool.
unsafe fn into_pool(
    pool: *mut ff::AVBufferRef,
    context: &ID3D11DeviceContext,
    picture: &ID3D11Texture2D,
    frame: *mut ff::AVFrame,
) -> Result<(), String> {
    ff::av_frame_unref(frame);
    let gb = ff::av_hwframe_get_buffer(pool, frame, 0);
    if gb < 0 {
        return Err(format!("get_buffer: {}", av_err_string(gb)));
    }
    let tex_ptr = (*frame).data[0] as *mut c_void;
    let slice = (*frame).data[1] as usize as u32;
    let tex = ID3D11Texture2D::from_raw_borrowed(&tex_ptr).ok_or("hwframe without texture")?;
    context.CopySubresourceRegion(tex, slice, 0, 0, 0, picture, 0, None);
    Ok(())
}
/// `convert::fit_rect` for the shader.
fn fit(w: u32, h: u32, out_w: u32, out_h: u32) -> Area {
    let r = crate::convert::fit_rect(w, h, out_w, out_h);
    [r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32]
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            if !self.frames.is_null() {
                ff::av_buffer_unref(&mut self.frames);
            }
            if !self.device.is_null() {
                ff::av_buffer_unref(&mut self.device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{select, VideoEncoder};
    use super::*;

    /// Real GPU encode: 2 s of a moving BGRA pattern through the zero-copy (or system) path.
    #[test]
    fn encodes_frames_on_this_gpu() {
        let d3d = D3D11Context::new(-1).unwrap();
        let Some(choice) = select(None) else { panic!("no encoder") };
        let mut enc = VideoEncoder::new(&d3d, choice.clone(), 1280, 720, 20_000, 4, 120, Default::default()).unwrap();
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let (w, h) = (1920u32, 1080u32);
        let mut packets = Vec::new();
        for i in 0..240i64 {
            let px: Vec<u8> = (0..w * h).flat_map(|p| [(p as i64 + i * 7) as u8, (i * 3) as u8, 128, 255]).collect();
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr() as _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut t = None;
            unsafe { d3d.device.CreateTexture2D(&desc, Some(&init), Some(&mut t)).unwrap() };
            packets.extend(enc.encode(&t.unwrap(), i * 8_333).unwrap()); // 120 fps for 2 s
        }
        packets.extend(enc.flush());
        let keys = packets.iter().filter(|p| p.is_keyframe).count();
        eprintln!(
            "{}: {} packets, {} keyframes, avg convert {} us, encode {} us",
            choice.friendly_name,
            packets.len(),
            keys,
            enc.timings.convert_us / enc.timings.frames,
            enc.timings.encode_us / enc.timings.frames
        );
        assert_eq!(packets.len(), 240);
        assert!(keys >= 1, "first frame must be a keyframe");
        assert!(packets.windows(2).all(|w| w[1].pts_us > w[0].pts_us));
        assert!(!enc.stream_spec().extra_data.is_empty(), "global header extradata (avcC) required");
    }

    /// Every pair of cards in this PC: made-up frames of one, encoded on the other; each comes out once, in order.
    #[test]
    fn encodes_on_another_card() {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let mut cards: Vec<D3D11Context> = Vec::new();
        for card in (0..4).filter_map(|i| D3D11Context::new(i).ok()) {
            if cards.iter().all(|c| c.adapter_name != card.adapter_name) {
                cards.push(card);
            }
        }
        for (i, j) in (0..cards.len()).flat_map(|i| (0..cards.len()).map(move |j| (i, j))).filter(|(i, j)| i != j) {
            let coder = cards[j].clone();
            let Some(choice) = super::super::select_for_adapter(super::super::available(), Some("H264"), coder.vendor_id)
                .filter(|c| is_vendor_matched(c.ffmpeg_name, coder.vendor_id) && !c.ffmpeg_name.contains("qsv"))
            else {
                continue;
            };
            let d3d = cards[i].clone().with_coder(coder);
            let mut enc = VideoEncoder::new(&d3d, choice, 1280, 720, 20_000, 4, 120, Default::default()).unwrap();
            let mut packets = Vec::new();
            for n in 0..90i64 {
                // another size on the way: the window was resized
                let (w, h) = if n < 60 { (1920u32, 1080u32) } else { (1600, 900) };
                let px: Vec<u32> = (0..w * h).map(|p| 0xff00_0000 | (p + n as u32 * 7)).collect();
                let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
                let desc = crate::shade::description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE);
                let mut texture = None;
                unsafe { d3d.device.CreateTexture2D(&desc, Some(&init), Some(&mut texture)).unwrap() };
                packets.extend(enc.encode(&texture.unwrap(), n * 8_333).unwrap());
            }
            packets.extend(enc.flush());
            println!("{} -> {}: {}", d3d.adapter_name, d3d.coder().adapter_name, enc.input.describe());
            let times: Vec<i64> = packets.iter().map(|p| p.pts_us).collect();
            assert_eq!(times, (0..90).map(|n| n * 8_333).collect::<Vec<_>>());
        }
    }

    /// Every card with ten bits makes an HDR clip of made-up bright pictures (one of them of an ordinary window), and
    /// the file says so. The others refuse, instead of an ordinary clip that only claims it.
    #[test]
    fn makes_hdr_clips() {
        use lag_ffi::media::Hdr10;
        use windows::Win32::Graphics::Direct3D11::*;
        let mastering = Hdr10 {
            primaries: [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]],
            darkest: 0.005,
            brightest: 1000.,
            average: 400.,
        };
        let picture = Picture { white: 203., hdr: Some(mastering) };
        let mut names = std::collections::HashSet::new();
        for card in (0..4).filter_map(|i| D3D11Context::new(i).ok()) {
            if !names.insert(card.adapter_name.clone()) {
                continue;
            }
            for tier in ["hevc", "av1"] {
                let found = super::super::select_for_adapter(super::super::available(), Some(tier), card.vendor_id);
                let Some(choice) = found.filter(|c| {
                    is_vendor_matched(c.ffmpeg_name, card.vendor_id) && c.ffmpeg_name.starts_with(tier)
                }) else {
                    continue;
                };
                let mut enc = match VideoEncoder::new(&card, choice.clone(), 1280, 720, 0, 4, 60, picture) {
                    Ok(enc) => enc,
                    Err(e) => {
                        println!("{}, {}: no HDR ({e})", card.adapter_name, choice.friendly_name);
                        continue;
                    }
                };
                let mut packets = Vec::new();
                for n in 0..60i64 {
                    let (w, h) = (1280u32, 720u32);
                    // 0 to 1000 nits from left to right as 16-bit floats, a square of white moves on it
                    let texture = if n % 10 == 9 {
                        let px = vec![0xffff_ffffu32; (w * h) as usize];
                        let init =
                            D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
                        let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
                        let desc = crate::shade::description(w, h, format, D3D11_BIND_SHADER_RESOURCE);
                        let mut made = None;
                        unsafe { card.device.CreateTexture2D(&desc, Some(&init), Some(&mut made)).unwrap() };
                        made.unwrap()
                    } else {
                        let px: Vec<[u16; 4]> = (0..w * h)
                            .map(|p| {
                                let light = (p % w * 4 / w) as u16;
                                // 1, 2, 4, 8 times 80 nits
                                [0x3c00 + light * 0x400; 4]
                            })
                            .collect();
                        let init =
                            D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 8, SysMemSlicePitch: 0 };
                        let desc = crate::shade::description(w, h, HDR_FORMAT, D3D11_BIND_SHADER_RESOURCE);
                        let mut made = None;
                        unsafe { card.device.CreateTexture2D(&desc, Some(&init), Some(&mut made)).unwrap() };
                        made.unwrap()
                    };
                    packets.extend(enc.encode(&texture, n * 16_667).unwrap());
                }
                packets.extend(enc.flush());
                assert_eq!(packets.len(), 60);
                let out = std::env::temp_dir().join(format!("lag-hdr-{}.mp4", choice.ffmpeg_name));
                assert!(crate::mux::write(&out.to_string_lossy(), &enc.stream_spec(), &packets, &[]));
                println!("{}, {}: {}", card.adapter_name, choice.friendly_name, out.display());
            }
        }
    }
}
