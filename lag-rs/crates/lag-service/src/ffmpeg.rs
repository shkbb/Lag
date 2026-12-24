//! FFmpeg / FFprobe as child processes: locating the bundled tools, running with progress + cancel, probing
//! files, picking the video encoder arguments. Shared by the editor (export, merge, thumbnails) and the library.
//! Before 2026-11-18 these lived inside views/editor.rs, with a second copy of the tool lookup in library.rs.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Lag's own `ffmpeg` / `ffprobe`: in the `ffmpeg` folder next to Lag, right next to Lag (Lag CLI on Windows: one
/// copy of the libraries for all), in the repository, else wherever the system finds one.
pub fn resolve_tool(name: &str) -> PathBuf {
    let exe_name = &format!("{name}{}", std::env::consts::EXE_SUFFIX);
    // the folder the FFmpeg libraries are in, on Linux with its bin/ (tools/ffmpeg-linux.sh)
    let bin = |dir: PathBuf| if cfg!(windows) { dir } else { dir.join("bin") };
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        let candidates = [bin(dir.join("ffmpeg")).join(exe_name), dir.join(exe_name)];
        if let Some(found) = candidates.into_iter().find(|c| c.exists()) {
            return found;
        }
    }
    let dev = option_env!("LAG_FFMPEG_DIR").filter(|_| cfg!(target_os = "linux")).map(PathBuf::from);
    let dev = dev.unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../InstantReplay/ffmpeg"));
    let dev_candidate = bin(dev).join(exe_name);
    if dev_candidate.exists() {
        return dev_candidate;
    }
    PathBuf::from(exe_name)
}

pub fn parse_progress_line(line: &str, expected_duration_sec: f64) -> Option<f64> {
    if expected_duration_sec <= 0.0 {
        return None;
    }
    let rest = line.trim().strip_prefix("out_time_ms=")?;
    let us: i64 = rest.parse().ok()?;
    if us < 0 {
        return None;
    }
    Some((us as f64 / 1_000_000.0 / expected_duration_sec * 100.0).clamp(0.0, 100.0))
}

/// One audio stream's shape: two files can be joined without re-encoding only when these match.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioFormat {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProbeResult {
    pub duration_sec: f64,
    pub audio_streams: usize,
    pub audio_titles: Vec<String>,
    pub video_width: i32,
    pub video_height: i32,
    /// FFmpeg codec name of the first video stream ("h264", "hevc", ...).
    pub video_codec: String,
    /// Every audio stream in file order.
    pub audio_formats: Vec<AudioFormat>,
    pub is_hdr: bool,
}
/// The transfer curves of HDR: PQ (HDR10, what Lag records) and HLG.
fn is_hdr_curve(name: &str) -> bool {
    matches!(name, "smpte2084" | "arib-std-b67")
}
/// FFmpeg filters that make an ordinary picture of an HDR clip's; pixel formats are up to what follows.
pub use lag_capture::hdr::TO_SDR as HDR_TO_SDR;

pub fn parse_ffprobe_json(json_str: &str) -> Option<ProbeResult> {
    let v: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let format_dur = v
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);

    let streams = v.get("streams").and_then(|s| s.as_array())?;
    let mut audio_streams = 0usize;
    let mut audio_titles = Vec::new();
    let mut audio_formats = Vec::new();
    let mut video_codec = String::new();
    let mut is_hdr = false;
    let mut video_width = 0i32;
    let mut video_height = 0i32;
    let mut stream_dur = 0.0f64;

    for st in streams {
        let codec_type = st.get("codec_type").and_then(|c| c.as_str()).unwrap_or("");
        let text = |k: &str| st.get(k).and_then(|c| c.as_str()).unwrap_or("").to_string();
        if codec_type == "audio" {
            audio_streams += 1;
            let tag = |key: &str| st.get("tags").and_then(|t| t.get(key)).and_then(|v| v.as_str());
            audio_titles.push(
                tag("handler_name")
                    .filter(|s| !s.is_empty() && *s != "SoundHandler")
                    .or_else(|| tag("title"))
                    .unwrap_or_default()
                    .to_owned(),
            );
            audio_formats.push(AudioFormat {
                codec: text("codec_name"),
                sample_rate: text("sample_rate").parse().unwrap_or(0),
                channels: st.get("channels").and_then(|c| c.as_u64()).unwrap_or(0) as u32,
            });
        } else if codec_type == "video" && video_width == 0 {
            video_codec = text("codec_name");
            is_hdr = is_hdr_curve(&text("color_transfer"));
            video_width = st.get("width").and_then(|w| w.as_i64()).unwrap_or(0) as i32;
            video_height = st.get("height").and_then(|h| h.as_i64()).unwrap_or(0) as i32;
            if stream_dur <= 0.0 {
                stream_dur = st
                    .get("duration")
                    .and_then(|d| d.as_str())
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .unwrap_or(0.0);
            }
        }
    }

    Some(ProbeResult {
        duration_sec: if format_dur > 0.0 { format_dur } else { stream_dur },
        audio_streams,
        audio_titles,
        video_width,
        video_height,
        video_codec,
        audio_formats,
        is_hdr,
    })
}

pub fn run_simple(args: &[String], cancel: &AtomicBool) -> Result<i32, String> {
    run_with_progress(args, cancel, None, 0.0, None)
}

pub fn run_with_progress(
    args: &[String],
    cancel: &AtomicBool,
    active_child: Option<&Arc<Mutex<Option<Child>>>>,
    expected_duration_sec: f64,
    on_progress: Option<&dyn Fn(f64)>,
) -> Result<i32, String> {
    let mut child = crate::system::quiet(resolve_tool("ffmpeg"))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    if let Some(slot) = active_child {
        if let Ok(mut g) = slot.lock() {
            *g = Some(child);
        }
    } else {
        // Poll-wait with cancel
        let err_drain = stderr.map(|s| {
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                let mut buf = Vec::new();
                let _ = std::io::Read::read_to_end(&mut r, &mut buf);
            })
        });
        if let Some(out) = stdout {
            let reader = BufReader::new(out);
            for line in reader.lines().map_while(Result::ok) {
                if cancel.load(Ordering::Acquire) {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = err_drain {
                        let _ = h.join();
                    }
                    return Err("cancelled".into());
                }
                if let Some(cb) = on_progress {
                    if let Some(p) = parse_progress_line(&line, expected_duration_sec) {
                        cb(p);
                    }
                }
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if let Some(h) = err_drain {
            let _ = h.join();
        }
        return Ok(status.code().unwrap_or(-1));
    }

    // Draining stderr on background thread so ffmpeg never blocks on a full pipe.
    let err_drain = stderr.map(|s| {
        std::thread::spawn(move || {
            let mut r = BufReader::new(s);
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut buf);
        })
    });

    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            if let Some(cb) = on_progress {
                if let Some(p) = parse_progress_line(&line, expected_duration_sec) {
                    cb(p);
                }
            }
        }
    }

    let slot = active_child.unwrap();
    let code = {
        let mut g = slot.lock().map_err(|_| "lock poisoned".to_string())?;
        if let Some(mut ch) = g.take() {
            if cancel.load(Ordering::Acquire) {
                let _ = ch.kill();
            }
            ch.wait().map_err(|e| e.to_string())?.code().unwrap_or(-1)
        } else {
            -1
        }
    };
    if let Some(h) = err_drain {
        let _ = h.join();
    }
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    Ok(code)
}

/// `<dir of source>/<stem>-<suffix>.<ext>`, or `-<suffix>2`, `-<suffix>3`, ... when that file exists:
/// outputs land next to their source and never overwrite anything.
pub fn unique_sibling_path(source: &str, suffix: &str, ext: &str) -> PathBuf {
    let p = Path::new(source);
    let dir = p.parent().unwrap_or_else(|| Path::new("."));
    let base = p.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let mut candidate = dir.join(format!("{base}-{suffix}.{ext}"));
    let mut i = 2usize;
    while candidate.exists() {
        candidate = dir.join(format!("{base}-{suffix}{i}.{ext}"));
        i += 1;
    }
    candidate
}

/// Runs ffprobe on `path` (blocking; call it off the UI thread). None = not a readable media file.
pub fn probe(path: &str) -> Option<ProbeResult> {
    let out = crate::system::quiet(resolve_tool("ffprobe"))
        .args(["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams", path])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))
}

/// Is the clip HDR? Blocking.
pub fn is_hdr(path: &str) -> bool {
    crate::system::quiet(resolve_tool("ffprobe"))
        .args(["-v", "quiet", "-select_streams", "v:0", "-show_entries", "stream=color_transfer", "-of", "csv=p=0", path])
        .output()
        .is_ok_and(|out| is_hdr_answer(&String::from_utf8_lossy(&out.stdout)))
}
/// ffprobe's CSV: with HDR side data in the stream a comma follows the name.
fn is_hdr_answer(csv: &str) -> bool {
    csv.split([',', '\r', '\n']).any(is_hdr_curve)
}
/// A picture out of the clip through `filter`, in ordinary colours if the clip is HDR.
pub fn still_filter(filter: &str, hdr: bool) -> String {
    if hdr {
        format!("{filter},{HDR_TO_SDR},format=yuv420p")
    } else {
        filter.to_owned()
    }
}

/// Does the video begin with frames that players hide? A cut made without encoding (lag-cli) keeps them from the key
/// frame on, and a stream copy would bring them back. Blocking.
pub fn has_hidden_start(path: &str) -> bool {
    crate::system::quiet(resolve_tool("ffprobe"))
        .args(["-v", "quiet", "-select_streams", "v:0", "-read_intervals", "%+#1"])
        .args(["-show_entries", "packet=flags", "-of", "csv=p=0", path])
        .output()
        .is_ok_and(|out| first_packet_is_hidden(&String::from_utf8_lossy(&out.stdout)))
}
/// ffprobe's packet flags: "K__" is a key frame, "KD_" one that is decoded and not shown.
fn first_packet_is_hidden(flags: &str) -> bool {
    flags.lines().next().is_some_and(|first| first.contains('D'))
}

/// H.264 encoder arguments: NVENC (constant quality 19) or x264 CRF 19. Callers retry with `nvenc = false`
/// when the NVENC run fails (no NVIDIA GPU, driver too old, session limit).
pub fn h264_args(nvenc: bool) -> Vec<String> {
    let args: &[&str] = if nvenc {
        &["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "vbr", "-cq", "19", "-b:v", "0"]
    } else {
        &["-c:v", "libx264", "-preset", "veryfast", "-crf", "19"]
    };
    args.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_is_told_from_ordinary_colours() {
        assert!(is_hdr_answer("smpte2084,\r\n") && is_hdr_answer("arib-std-b67\n"));
        assert!(!is_hdr_answer("bt709\r\n") && !is_hdr_answer(""));
    }

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress_line("out_time_ms=2500000", 10.0), Some(25.0));
        assert_eq!(parse_progress_line("out_time_ms=15000000", 10.0), Some(100.0));
        assert_eq!(parse_progress_line("frame=120", 10.0), None);
        assert_eq!(parse_progress_line("out_time_ms=1", 0.0), None);
    }

    #[test]
    fn probe_reads_codecs_and_audio_formats() {
        let json = r#"{"format":{"duration":"12.5"},"streams":[
            {"codec_type":"video","codec_name":"hevc","width":2580,"height":1080},
            {"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2},
            {"codec_type":"audio","codec_name":"aac","sample_rate":"44100","channels":1}]}"#;
        let p = parse_ffprobe_json(json).unwrap();
        assert_eq!((p.video_codec.as_str(), p.video_width, p.video_height), ("hevc", 2580, 1080));
        assert_eq!(p.audio_streams, 2);
        assert_eq!(p.audio_formats[1], AudioFormat { codec: "aac".into(), sample_rate: 44100, channels: 1 });
        assert_eq!(p.duration_sec, 12.5);
    }

    #[test]
    fn hidden_first_frame() {
        assert!(first_packet_is_hidden("KD_\r\n"));
        assert!(!first_packet_is_hidden("K__\n__D\n"));
        assert!(!first_packet_is_hidden(""));
    }

    #[test]
    fn encoder_args() {
        assert_eq!(h264_args(true)[1], "h264_nvenc");
        assert_eq!(h264_args(false)[1], "libx264");
    }
}
