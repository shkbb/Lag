//! Lag's own short sounds (Linux; Windows plays a WAV file itself).
use crate::{aac::Resampler, AudioError, PcmFormat, Result};
use std::time::{Duration, Instant};

/// Plays a WAV file on the default output; returns when it has been heard.
pub fn play_wav(file: &[u8]) -> Result<()> {
    let frames = decode(file)?;
    // what is written last still has to come out of the speakers
    let heard = Duration::from_secs_f64(frames.len() as f64 / 48_000.0) + Duration::from_millis(250);
    let mut left = frames.into_iter();
    let mut begun = None;
    crate::pulse::play(
        None,
        || {},
        |pause| {
            std::thread::sleep(pause);
            begun.get_or_insert_with(Instant::now).elapsed() > heard
        },
        |out| out.fill_with(|| left.next().unwrap_or_default()),
    )
}
/// 48 kHz stereo.
fn decode(file: &[u8]) -> Result<Vec<[f32; 2]>> {
    let (format, data) = parse(file).ok_or_else(|| AudioError("not a WAV file".into()))?;
    let mut resampler = Resampler::new(format)?;
    let n = resampler.convert(&data[..data.len() - data.len() % format.block_align()])?;
    Ok(resampler.samples(n).collect())
}
fn parse(file: &[u8]) -> Option<(PcmFormat, &[u8])> {
    let u16_at = |b: &[u8], at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |b: &[u8], at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    if file.get(..4)? != b"RIFF" || file.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut rest, mut format) = (file.get(12..)?, None);
    loop {
        let (name, length) = (rest.get(..4)?, u32_at(rest, 4)? as usize);
        let body = rest.get(8..)?;
        let body = &body[..length.min(body.len())];
        match name {
            b"fmt " => {
                let (kind, bits) = (u16_at(body, 0)?, u16_at(body, 14)?);
                // 1 = whole numbers, 3 = floating point, 0xfffe = told further on
                let kind = if kind == 0xfffe { u16_at(body, 24)? } else { kind };
                format = Some(PcmFormat {
                    channels: u16_at(body, 2)?,
                    sample_rate: u32_at(body, 4)?,
                    is_float: kind == 3,
                    bits_per_sample: bits,
                });
            }
            b"data" => return Some((format?, body)),
            _ => {}
        }
        rest = rest.get(8 + length + length % 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lags_own_sounds_can_be_played() {
        for file in ["save.wav", "screenshot.wav"] {
            let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../lag-service/src/assets");
            let bytes = std::fs::read(assets.join(file)).unwrap();
            let (format, data) = parse(&bytes).unwrap();
            assert!(data.len() > 1000 && format.sample_rate >= 8000, "{file}: {format:?}");
            let frames = decode(&bytes).unwrap();
            let seconds = data.len() as f64 / format.block_align() as f64 / format.sample_rate as f64;
            assert!((frames.len() as f64 / 48_000.0 - seconds).abs() < 0.01, "{file}");
            assert!(frames.iter().any(|f| f[0].abs() > 0.01), "{file} is silent");
        }
    }
    #[test]
    fn a_broken_file_is_refused() {
        assert!(parse(b"RIFF").is_none());
        assert!(parse(b"RIFF\0\0\0\0WAVEdata\xff\xff\xff\xff").is_none());
    }
}
