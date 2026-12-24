//! A saved clip from end to end on every OS, without a screen, a sound device or a hardware encoder:
//! x264 + the recording's own AAC tracks -> the replay ring -> the muxer -> a file that is read back and decoded.
use lag_audio::{AudioTracks, PcmFormat};
use lag_capture::carry::{transcode_stitch_with, OwnedAudioTrack, StitchEncoder, StitchPart};
use lag_capture::mux::{self, AudioTrack};
use lag_capture::ring::PacketRing;
use lag_ffi::ffmpeg as ff;
use lag_ffi::media::{EncodedPacket, StreamSpec};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

const FPS: i64 = 30;

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lag clip {name} {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ffmpeg() -> PathBuf {
    if cfg!(windows) {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../InstantReplay/ffmpeg/ffmpeg.exe")
    } else {
        Path::new(&std::env::var("LAG_FFMPEG_DIR").expect("LAG_FFMPEG_DIR")).join("bin/ffmpeg")
    }
}

/// `seconds` of a moving gradient, a keyframe every second, no B-frames (as the engine records).
fn video(width: i32, height: i32, seconds: i64) -> (StreamSpec, Vec<EncodedPacket>) {
    unsafe {
        let codec = ff::avcodec_find_encoder_by_name(c"libx264".as_ptr());
        assert!(!codec.is_null(), "libx264 missing");
        let mut ctx = ff::avcodec_alloc_context3(codec);
        (*ctx).width = width;
        (*ctx).height = height;
        (*ctx).pix_fmt = ff::AV_PIX_FMT_YUV420P;
        (*ctx).time_base = ff::AVRational { num: 1, den: 1_000_000 };
        (*ctx).framerate = ff::AVRational { num: FPS as i32, den: 1 };
        (*ctx).gop_size = FPS as i32;
        (*ctx).max_b_frames = 0;
        (*ctx).flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        ff::av_opt_set((*ctx).priv_data, c"preset".as_ptr(), c"ultrafast".as_ptr(), 0);
        assert_eq!(ff::avcodec_open2(ctx, codec, null_mut()), 0);
        let mut frame = ff::av_frame_alloc();
        (*frame).format = ff::AV_PIX_FMT_YUV420P;
        (*frame).width = width;
        (*frame).height = height;
        assert_eq!(ff::av_frame_get_buffer(frame, 0), 0);
        let mut packet = ff::av_packet_alloc();
        let mut out = Vec::new();
        for i in 0..=seconds * FPS {
            let last = i == seconds * FPS;
            if !last {
                assert!(ff::av_frame_make_writable(frame) >= 0);
                for (plane, h) in [(0, height), (1, height / 2), (2, height / 2)] {
                    let stride = (*frame).linesize[plane] as usize;
                    let px = std::slice::from_raw_parts_mut((*frame).data[plane], stride * h as usize);
                    for (n, p) in px.iter_mut().enumerate() {
                        *p = ((n % stride + n / stride) as i64 + i * 3) as u8;
                    }
                }
                (*frame).pts = i * 1_000_000 / FPS;
            }
            assert_eq!(ff::avcodec_send_frame(ctx, if last { null() } else { frame }), 0);
            while ff::avcodec_receive_packet(ctx, packet) >= 0 {
                let data = std::slice::from_raw_parts((*packet).data, (*packet).size as usize);
                let key = (*packet).flags & ff::AV_PKT_FLAG_KEY as i32 != 0;
                out.push(EncodedPacket::new(data, (*packet).pts, (*packet).dts, key));
                ff::av_packet_unref(packet);
            }
        }
        let extra = std::slice::from_raw_parts((*ctx).extradata, (*ctx).extradata_size as usize).to_vec();
        ff::av_packet_free(&mut packet);
        ff::av_frame_free(&mut frame);
        ff::avcodec_free_context(&mut ctx);
        let spec = StreamSpec {
            hdr: None,
            codec_id: ff::AV_CODEC_ID_H264,
            is_video: true,
            width,
            height,
            sample_rate: 0,
            channels: 0,
            extra_data: extra,
        };
        (spec, out)
    }
}

/// The three tracks of a recording with separate sound: a tone from the system, another one from the microphone.
fn audio(seconds: i64) -> Vec<OwnedAudioTrack> {
    let tone = |from: usize, freq: f32| -> Vec<u8> {
        (from..from + 480)
            .flat_map(|i| {
                let v = ((std::f32::consts::TAU * freq * i as f32 / 48000.).sin() * 0.3).to_le_bytes();
                [v, v].concat()
            })
            .collect()
    };
    let tracks = AudioTracks::new(PcmFormat::SYSTEM, true).unwrap();
    let mut packets = Vec::new();
    for chunk in 0..seconds as usize * 100 {
        let at = chunk as i64 * 10_000;
        packets.extend(tracks.encode_mic(&tone(chunk * 480, 880.), PcmFormat::SYSTEM, at).unwrap());
        packets.extend(tracks.encode_system(&tone(chunk * 480, 440.), at).unwrap());
    }
    packets.extend(tracks.flush().unwrap());
    let specs = tracks.specs();
    specs
        .iter()
        .enumerate()
        .map(|(i, spec)| OwnedAudioTrack {
            spec: spec.stream.clone().expect("every track got sound"),
            packets: packets.iter().filter(|p| p.track_index == i).map(|p| p.packet.clone()).collect(),
            title: spec.name.into(),
        })
        .collect()
}

#[derive(Debug, PartialEq)]
struct Stream {
    video: bool,
    title: String,
    default: bool,
    size: (i32, i32),
    /// decoded frames; samples for sound
    decoded: i64,
}
/// Opens a file as any player would and decodes all of it.
fn read(path: &Path) -> (f64, Vec<Stream>) {
    unsafe {
        let name = CString::new(path.to_str().unwrap()).unwrap();
        let mut fmt = null_mut();
        assert_eq!(ff::avformat_open_input(&mut fmt, name.as_ptr(), null(), null_mut()), 0, "{path:?}");
        assert!(ff::avformat_find_stream_info(fmt, null_mut()) >= 0);
        let count = (*fmt).nb_streams as usize;
        let mut decoders = Vec::new();
        let mut streams = Vec::new();
        for i in 0..count {
            let st = *(*fmt).streams.add(i);
            let par = (*st).codecpar;
            let codec = ff::avcodec_find_decoder((*par).codec_id);
            let ctx = ff::avcodec_alloc_context3(codec);
            assert!(ff::avcodec_parameters_to_context(ctx, par) >= 0);
            assert_eq!(ff::avcodec_open2(ctx, codec, null_mut()), 0);
            decoders.push(ctx);
            // mp4 has no track title of its own: players show the handler name
            let title = [c"title", c"handler_name"]
                .iter()
                .map(|key| ff::av_dict_get((*st).metadata, key.as_ptr(), null(), 0))
                .find(|entry| !entry.is_null())
                .map_or(String::new(), |entry| CStr::from_ptr((*entry).value).to_string_lossy().into_owned());
            streams.push(Stream {
                video: (*par).codec_type == ff::AVMEDIA_TYPE_VIDEO,
                title,
                default: (*st).disposition & ff::AV_DISPOSITION_DEFAULT as i32 != 0,
                size: ((*par).width, (*par).height),
                decoded: 0,
            });
        }
        let mut packet = ff::av_packet_alloc();
        let mut frame = ff::av_frame_alloc();
        let mut take = |i: usize, packet: *const ff::AVPacket| {
            assert_eq!(ff::avcodec_send_packet(decoders[i], packet), 0, "stream {i} does not decode");
            while ff::avcodec_receive_frame(decoders[i], frame) >= 0 {
                streams[i].decoded += if streams[i].video { 1 } else { (*frame).nb_samples as i64 };
                ff::av_frame_unref(frame);
            }
        };
        while ff::av_read_frame(fmt, packet) >= 0 {
            take((*packet).stream_index as usize, packet);
            ff::av_packet_unref(packet);
        }
        (0..count).for_each(|i| take(i, null()));
        let duration = (*fmt).duration as f64 / 1e6;
        ff::av_frame_free(&mut frame);
        ff::av_packet_free(&mut packet);
        for mut ctx in decoders {
            ff::avcodec_free_context(&mut ctx);
        }
        ff::avformat_close_input(&mut fmt);
        (duration, streams)
    }
}

#[test]
fn a_replay_is_saved_and_plays_in_every_container() {
    let dir = Dir::new("save");
    let (spec, packets) = video(320, 180, 8);
    let ring = PacketRing::new(5.0);
    packets.into_iter().for_each(|p| ring.add(p));
    let (clip, base) = ring.snapshot(None);
    assert!(clip[0].is_keyframe && clip[0].pts_us == 0 && base > 0);
    let tracks: Vec<_> = audio(8)
        .into_iter()
        .map(|t| {
            let packets: Vec<_> = t.packets.iter().filter(|p| p.pts_us >= base).map(|p| p.shifted(-base)).collect();
            OwnedAudioTrack { packets, ..t }
        })
        .collect();
    for ext in ["mp4", "mov", "mkv"] {
        // not only ASCII: a clip is named after its game
        let path = dir.0.join(format!("Відьмак 3.{ext}"));
        let mux_tracks: Vec<AudioTrack> = tracks.iter().map(OwnedAudioTrack::as_mux).collect();
        assert!(mux::write(path.to_str().unwrap(), &spec, &clip, &mux_tracks), "{ext}");
        let (seconds, streams) = read(&path);
        assert!((5.0..6.1).contains(&seconds), "{ext}: {seconds}");
        assert_eq!(streams.len(), 4, "{ext}: {streams:?}");
        assert!(streams[0].video && streams[0].size == (320, 180) && streams[0].default, "{ext}: {streams:?}");
        assert_eq!(streams[0].decoded, clip.len() as i64, "{ext}: every recorded frame is in the clip");
        let names: Vec<_> = streams[1..].iter().map(|s| (s.title.as_str(), s.default)).collect();
        assert_eq!(names, [("All audio", true), ("System audio", false), ("Microphone", false)], "{ext}");
        for s in &streams[1..] {
            assert!((s.decoded as f64 / 48000. - seconds).abs() < 0.2, "{ext}: {s:?} in {seconds} s");
        }
    }
}

#[test]
fn a_still_screen_is_a_clip_that_plays() {
    let dir = Dir::new("still");
    let (spec, packets) = video(320, 180, 1);
    let tracks = audio(4);
    for ext in ["mp4", "mov", "mkv"] {
        for sound in [&tracks[..], &[]] {
            let path = dir.0.join(format!("still-{}.{ext}", sound.len()));
            let sound: Vec<AudioTrack> = sound.iter().map(OwnedAudioTrack::as_mux).collect();
            assert!(mux::write(path.to_str().unwrap(), &spec, &packets[..1], &sound), "{ext}");
            let (seconds, streams) = read(&path);
            assert_eq!(streams[0].decoded, 1, "{ext}, {} sounds: {streams:?}", sound.len());
            assert!(sound.is_empty() || (3.8..4.2).contains(&seconds), "{ext}: {seconds}");
        }
    }
}

#[test]
fn halves_of_different_size_are_joined_by_the_bundled_ffmpeg() {
    let dir = Dir::new("stitch");
    let (head_spec, head) = video(320, 240, 2);
    let (live_spec, live) = video(320, 180, 3);
    let (head_audio, live_audio) = (audio(2), audio(3));
    let path = dir.0.join("joined.mp4");
    let encoder = StitchEncoder { bitrate_kbps: 2000, preset: 1, video_encoder: "libx264" };
    let head = StitchPart { spec: &head_spec, video: &head, audio: &head_audio };
    let live = StitchPart { spec: &live_spec, video: &live, audio: &live_audio };
    assert!(transcode_stitch_with(&ffmpeg(), path.to_str().unwrap(), head, live, encoder));
    let (seconds, streams) = read(&path);
    assert!((4.8..5.3).contains(&seconds), "{seconds}");
    assert_eq!(streams.len(), 4, "{streams:?}");
    assert_eq!(streams[0].size, (320, 180), "the live half sets the size");
    assert!((140..=160).contains(&streams[0].decoded), "{streams:?}");
}
