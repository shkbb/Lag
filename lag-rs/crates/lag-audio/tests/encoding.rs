//! The AAC encoder, the tracks and the noise suppression, without any device: the same on every OS.
mod common;
use common::decode;
use lag_audio::{AacAudioEncoder, AudioTracks, MicDenoiser, PcmFormat};

fn sine(start: usize, frames: usize) -> Vec<u8> {
    (start..start + frames)
        .flat_map(|i| {
            let v = (std::f32::consts::TAU * 440. * i as f32 / 48000.).sin() * 0.35;
            [v.to_le_bytes(), v.to_le_bytes()].concat()
        })
        .collect()
}

#[test]
fn aac_sine_gap_padding_and_timeline() {
    let encoder = AacAudioEncoder::new(PcmFormat::SYSTEM, 160).unwrap();
    let mut packets = Vec::new();
    // 0..250ms sine, 250..500ms silence, 500..1000ms sine.
    for chunk in 0..25 {
        packets.extend(encoder.encode(&sine(chunk * 480, 480), chunk as i64 * 10000).unwrap());
    }
    for chunk in 50..100 {
        packets.extend(encoder.encode(&sine(chunk * 480, 480), chunk as i64 * 10000).unwrap());
    }
    packets.extend(encoder.pump_silence_to(1_000_000).unwrap());
    assert_eq!(encoder.written_samples(), 48000);
    packets.extend(encoder.flush().unwrap());
    assert_eq!(packets.len(), 47); // 46 complete frames + AAC priming; partial 896 samples stay in FIFO.
    assert_eq!(packets[0].pts_us, -21333);
    assert!(packets
        .windows(2)
        .all(|w| w[1].pts_us > w[0].pts_us && (21333..=21334).contains(&(w[1].pts_us - w[0].pts_us))));
    assert!(packets.iter().all(|p| p.is_keyframe && p.pts_us == p.dts_us && !p.data.is_empty()));
    let spec = encoder.get_stream_spec();
    assert_eq!((spec.sample_rate, spec.channels), (48000, 2));
    assert!(!spec.extra_data.is_empty());
    let decoded = decode(&packets, &spec.extra_data);
    assert_eq!(decoded.len(), packets.len() * 1024);
    let rms = |range: std::ops::Range<usize>| {
        (decoded[range.clone()].iter().map(|x| x * x).sum::<f32>() / range.len() as f32).sqrt()
    };
    // Decoder output includes one priming frame; avoid transition edges and transform ringing.
    assert!(rms(4000..10000) > 0.15);
    assert!(rms(17000..22000) < 0.005, "silence padding must encode silence");
    assert!(rms(28000..40000) > 0.15);
    assert!(encoder.flush().unwrap().is_empty());
}
#[test]
fn silence_pump_mixes_microphone_and_recovers_after_large_gaps() {
    let e = AacAudioEncoder::new(PcmFormat::SYSTEM, 160).unwrap();
    e.encode_mic(&sine(0, 4800), PcmFormat::SYSTEM).unwrap();
    let mut packets = e.pump_silence_to(100000).unwrap();
    assert_eq!(e.written_samples(), 4800);
    packets.extend(e.flush().unwrap());
    let decoded = decode(&packets, &e.get_stream_spec().extra_data);
    assert!(decoded.iter().any(|x| x.abs() > 0.1), "mic must survive silent system audio");
    let e = AacAudioEncoder::new(PcmFormat::SYSTEM, 160).unwrap();
    let mut packets = e.pump_silence_to(100_000).unwrap();
    packets.extend(e.pump_silence_to(50_000_000).unwrap());
    packets.extend(e.encode(&sine(0, 4800), 50_000_000).unwrap());
    packets.extend(e.flush().unwrap());
    assert!(packets.len() < 20);
    assert!(packets.windows(2).all(|w| w[1].pts_us > w[0].pts_us));
    assert!(packets.last().unwrap().pts_us >= 50_000_000);
    assert_eq!(e.written_samples(), 2_404_800);
    let e = AacAudioEncoder::new(PcmFormat::SYSTEM, 160).unwrap();
    e.pump_silence_to(5_000_000).unwrap();
    assert_eq!(e.written_samples(), 240000);
}
#[test]
fn separate_tracks_are_ordered_and_microphone_is_lazy() {
    let tracks = AudioTracks::new(PcmFormat::SYSTEM, true).unwrap();
    let specs = tracks.specs();
    assert_eq!(specs.iter().map(|s| s.name).collect::<Vec<_>>(), ["All audio", "System audio", "Microphone"]);
    assert!(specs[2].stream.is_none());
    let packets = tracks.pump_silence_to(100000).unwrap();
    assert!(packets.iter().all(|p| p.track_index < 2));
    let mono = PcmFormat { channels: 1, ..PcmFormat::SYSTEM };
    tracks.encode_mic(&vec![0; 1920], mono, 100000).unwrap();
    assert!(tracks.specs()[2].stream.is_some());
    tracks.pump_silence_to(200000).unwrap();
    tracks.flush().unwrap();
    let single = AudioTracks::new(PcmFormat::SYSTEM, false).unwrap();
    assert_eq!(single.specs()[0].name, "Audio");
}

#[test]
fn unsupported_pcm_is_rejected_before_native_reads() {
    for format in [
        PcmFormat { bits_per_sample: 16, ..PcmFormat::SYSTEM },
        PcmFormat { bits_per_sample: 24, is_float: false, ..PcmFormat::SYSTEM },
        PcmFormat { channels: 0, ..PcmFormat::SYSTEM },
    ] {
        assert!(AacAudioEncoder::new(format, 160).is_err());
    }
}
#[test]
fn rnnoise_real_model_processes_one_second_noise() {
    let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../InstantReplay/rnnoise/std.rnnn");
    assert!(model.is_file(), "required bundled std.rnnn fixture missing: {}", model.display());
    let mut d = MicDenoiser::new(model);
    d.enabled = true;
    let mut seed = 42u32;
    let mut total = 0;
    for _ in 0..100 {
        let mut noise = Vec::with_capacity(3840);
        for _ in 0..960 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let v = (seed as f64 / u32::MAX as f64 - 0.5) as f32 * 0.05;
            noise.extend_from_slice(&v.to_le_bytes());
        }
        let out = d.process(&noise, 48000, 2).expect("real arnndn graph must build and process");
        total += out.len();
        assert!(out.as_chunks::<4>().0.iter().all(|b| f32::from_le_bytes(*b).is_finite()));
    }
    assert!((48000 * 8 - 9600..=48000 * 8 + 9600).contains(&total), "unexpected output byte count {total}");
    d.enabled = false;
    assert!(d.process(&[0; 80], 48000, 2).is_none());
}
