//! Mirrors Services/VfrCapture/WasapiAudioSource.cs: endpoint/app mixer and mic DSP ordering.
use crate::{
    options::{DeviceChoice, Switch},
    pcm,
    router::{is_discord, Queue, RouterThread},
    stream::{CaptureStream, Target},
    AudioSourceOptions, MicDenoiser, NoiseGate, PcmFormat, Result,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::Duration,
};
pub struct AudioControls {
    mic_gain: AtomicU32,
    muted: AtomicBool,
    auto: AtomicBool,
    threshold: AtomicU32,
    suppression: AtomicBool,
}
impl Default for AudioControls {
    fn default() -> Self {
        Self {
            mic_gain: AtomicU32::new(1f32.to_bits()),
            muted: AtomicBool::new(false),
            auto: AtomicBool::new(true),
            threshold: AtomicU32::new(0.08f32.to_bits()),
            suppression: AtomicBool::new(false),
        }
    }
}
impl AudioControls {
    pub fn set_mic_volume(&self, gain: f32) {
        self.mic_gain.store(gain.max(0.).to_bits(), Ordering::Relaxed);
    }
    pub fn set_mic_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }
    pub fn set_input_gate(&self, auto: bool, threshold: f32) {
        self.auto.store(auto, Ordering::Relaxed);
        self.threshold.store(threshold.to_bits(), Ordering::Relaxed);
    }
    pub fn set_noise_suppression(&self, on: bool) {
        self.suppression.store(on, Ordering::Relaxed);
    }
    pub(crate) fn configure(&self, gate: &mut NoiseGate, denoiser: &mut MicDenoiser) {
        gate.auto = self.auto.load(Ordering::Relaxed);
        gate.manual_threshold = f32::from_bits(self.threshold.load(Ordering::Relaxed));
        denoiser.enabled = self.suppression.load(Ordering::Relaxed);
    }
}
pub(crate) type PcmCallback = Arc<dyn Fn(&[u8], PcmFormat) + Send + Sync>;
pub(crate) type SplitCallback = Arc<dyn Fn(&[u8], &[u8], &[u8]) + Send + Sync>;
pub struct AudioSource {
    /// Game / apps / switching system audio; None = one plain loopback of the whole system for ever.
    router: Option<RouterThread>,
    pub(crate) split: bool,
    controls: Arc<AudioControls>,
    game_format: PcmFormat,
    loopback: Option<CaptureStream>,
    mic: Switch<CaptureStream>,
    microphone: DeviceChoice,
    system: DeviceChoice,
    mix_stop: Option<crossbeam_channel::Sender<()>>,
    mixer: Option<JoinHandle<()>>,
}
impl AudioSource {
    /// PCM callbacks execute on audio workers; retain bytes only by copying. Do not acquire video locks.
    pub fn start(
        options: AudioSourceOptions,
        game: impl Fn(&[u8], PcmFormat) + Send + Sync + 'static,
        mic: impl Fn(&[u8], PcmFormat) + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::start_with_controls(options, Arc::new(AudioControls::default()), Arc::new(game), Arc::new(mic))
    }
    pub fn start_with_controls(
        options: AudioSourceOptions,
        controls: Arc<AudioControls>,
        game: PcmCallback,
        mic_callback: PcmCallback,
    ) -> Result<Self> {
        Self::start_split(options, controls, game, mic_callback, None)
    }
    pub(crate) fn start_split(
        options: AudioSourceOptions,
        controls: Arc<AudioControls>,
        game: PcmCallback,
        mic_callback: PcmCallback,
        split: Option<SplitCallback>,
    ) -> Result<Self> {
        let microphone = DeviceChoice::new(options.microphone_id.clone());
        let mut s = Self {
            router: None,
            split: false,
            controls: controls.clone(),
            game_format: PcmFormat::SYSTEM,
            loopback: None,
            mic: Switch::new(mic_opener(microphone.clone(), options.mic_mono, controls, mic_callback)),
            microphone,
            system: DeviceChoice::new(options.system_device_id.clone()),
            mix_stop: None,
            mixer: None,
        };
        if options.apps_mode || options.by_target {
            // Which tracks a clip has is fixed for the session, whatever runs now: Discord may start later.
            let only_discord = matches!(options.apps.as_slice(), [(exe, _)] if is_discord(exe));
            let split = split.filter(|_| options.game_enabled && only_discord);
            s.split = split.is_some();
            let (router, layout) = RouterThread::start(options.clone(), s.system.clone())?;
            s.router = Some(router);
            let (tx, rx) = crossbeam_channel::bounded(1);
            s.mix_stop = Some(tx);
            s.mixer = Some(std::thread::Builder::new().name("AudioAppMixer".into()).spawn(move || {
                let mut mixer = AppMixer::new(layout.queues.len());
                let mut pace = MixPacer::new(std::time::Instant::now());
                let mut mixed = Vec::new();
                let mut stems = [Vec::new(), Vec::new()];
                let mut bytes = [Vec::new(), Vec::new(), Vec::new()];
                let timer = crossbeam_channel::tick(Duration::from_millis(10));
                loop {
                    crossbeam_channel::select! { recv(rx) -> _ => break, recv(timer) -> _ => {} }
                    let frames = pace.due(std::time::Instant::now());
                    if frames == 0 {
                        continue;
                    }
                    mixed.resize(frames * 2, 0f32);
                    let separate = split.is_some().then_some(Stems { pcm: &mut stems, of: &layout.stems });
                    mixer.mix_into(&layout.queues, &mut mixed, separate);
                    to_bytes(&mixed, &mut bytes[0]);
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if let Some(cb) = &split {
                            to_bytes(&stems[0], &mut bytes[1]);
                            to_bytes(&stems[1], &mut bytes[2]);
                            cb(&bytes[0], &bytes[1], &bytes[2]);
                        } else {
                            game(&bytes[0], PcmFormat::SYSTEM);
                        }
                    }));
                }
            })?);
        } else if options.system_enabled {
            s.start_system(&options, game)?;
        } else {
            log::info!("[WasapiAudioSource] system audio disabled (mic-only / silent system).");
        }
        if s.microphone.id().as_deref() == Some("") {
            log::info!("[WasapiAudioSource] mic disabled.");
        } else {
            s.mic.open_now();
        }
        Ok(s)
    }
    fn start_system(&mut self, o: &AudioSourceOptions, game: PcmCallback) -> Result<()> {
        let gain = o.system_volume.max(0.);
        let c = CaptureStream::start(Target::Render(self.system.clone()), move |b, f| {
            if f.is_float && gain != 1. {
                pcm::gain(b, gain);
            }
            game(b, f);
        })?;
        self.game_format = c.format;
        let f = c.format;
        log::info!(
            "[WasapiAudioSource] Loopback (full system) on '{}': {}Hz {}ch {}bit {}.",
            c.name,
            f.sample_rate,
            f.channels,
            f.bits_per_sample,
            encoding(f)
        );
        self.loopback = Some(c);
        Ok(())
    }
    /// The recorded game changed (its new PID, 0 = the desktop): the sound follows. Returns at once.
    pub fn set_game(&self, pid: u32) {
        if let Some(r) = &self.router {
            r.set_game(pid);
        }
    }
    /// Another microphone (None = Windows' default, Some("") = none) and another output whose sound is "everything
    /// the PC plays": the captures move over, the tracks and the replay so far stay. Returns at once.
    pub fn set_devices(&self, microphone: Option<String>, system: Option<String>) {
        self.system.set(system);
        let on = microphone.as_deref() != Some("");
        if on {
            self.microphone.set(microphone);
        }
        self.mic.set(on);
    }
    pub fn controls(&self) -> Arc<AudioControls> {
        self.controls.clone()
    }
    pub fn game_format(&self) -> PcmFormat {
        self.game_format
    }
    pub fn stop(&mut self) {
        if let Some(tx) = self.mix_stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.mixer.take() {
            let _ = t.join();
        }
        self.router.take();
        self.mic.close();
        self.loopback.take();
    }
}
impl Drop for AudioSource {
    fn drop(&mut self) {
        self.stop();
    }
}
/// Opens the chosen microphone; opened again after it was off, it keeps the format its track began with.
fn mic_opener(
    device: DeviceChoice,
    mono: bool,
    controls: Arc<AudioControls>,
    callback: PcmCallback,
) -> impl Fn() -> Option<CaptureStream> {
    let keep = Mutex::new(None);
    move || {
        let (controls, mic_callback) = (controls.clone(), callback.clone());
        let mut gate = NoiseGate::default();
        let mut last_gain = 1.;
        let mut denoiser = MicDenoiser::default();
        let mut processed = Vec::new();
        let mut keep = keep.lock().unwrap();
        match CaptureStream::start_as(Target::Mic(device.clone()), *keep, move |b, mut format| {
            if b.is_empty() || controls.muted.load(Ordering::Relaxed) {
                return;
            }
            if !format.is_float {
                mic_callback(b, format);
                return;
            }
            let raw = pcm::peak(b, format);
            let gain = f32::from_bits(controls.mic_gain.load(Ordering::Relaxed));
            if gain != 1. {
                pcm::gain(b, gain);
            }
            controls.configure(&mut gate, &mut denoiser);
            let g = gate.process(pcm::curve(raw), format.duration(b.len()));
            if g < 0.999 || last_gain < 0.999 {
                pcm::ramp(b, last_gain, g);
            }
            last_gain = g;
            let data = denoiser.process(b, format.sample_rate, format.channels).unwrap_or(b);
            if data.is_empty() {
                return;
            }
            if mono && format.channels == 2 {
                processed.clear();
                for frame in data.as_chunks::<8>().0.iter() {
                    let l = f32::from_le_bytes(frame[..4].try_into().unwrap());
                    let r = f32::from_le_bytes(frame[4..].try_into().unwrap());
                    processed.extend_from_slice(&((l + r) * 0.5).to_le_bytes());
                }
                format.channels = 1;
                mic_callback(&processed, format);
            } else {
                mic_callback(data, format);
            }
        }) {
            Ok(c) => {
                let f = c.format;
                *keep = Some(f);
                log::info!(
                    "[WasapiAudioSource] Mic '{}': {}Hz {}ch {}bit {}.",
                    c.name,
                    f.sample_rate,
                    f.channels,
                    f.bits_per_sample,
                    encoding(f)
                );
                Some(c)
            }
            Err(e) => {
                log::warn!("[WasapiAudioSource] mic unavailable — game audio only: {e}");
                None
            }
        }
    }
}
fn encoding(f: PcmFormat) -> &'static str {
    if f.is_float {
        "IeeeFloat"
    } else {
        "Pcm"
    }
}

fn to_bytes(samples: &[f32], out: &mut Vec<u8>) {
    out.clear();
    out.extend(samples.iter().flat_map(|v| v.clamp(-1., 1.).to_le_bytes()));
}

/// Per-app loopback mixer (apps mode). Owner, 2026-11-16: "crackling" in saved replays. The old mixer took a
/// fixed 20 ms from every queue on every 20 ms tick; capture packets and the tick both jitter, so a queue was
/// often a few samples short and the rest of the block became silence -> ~80-sample zero holes (clicks) that
/// also pushed the audio later each time. Now each source keeps a small jitter buffer: it only plays once
/// MIX_PRIME samples are queued, and only drops back to silence when it really ran dry (app went quiet).
pub(crate) struct AppMixer {
    primed: Vec<bool>,
}
/// 30 ms of interleaved 48 kHz stereo.
pub(crate) const MIX_PRIME: usize = 2 * 48 * 30;
/// Backlog above this (clock drift / stalled consumer) is trimmed back to MIX_PRIME: a rare single skip
/// instead of ever-growing latency.
pub(crate) const MIX_HIGH: usize = MIX_PRIME + 2 * 48 * 120;
/// The mix split into separate tracks: `of[queue]` = the track that queue belongs to.
pub(crate) struct Stems<'a> {
    pub pcm: &'a mut [Vec<f32>; 2],
    pub of: &'a [usize],
}
impl AppMixer {
    pub(crate) fn new(sources: usize) -> Self {
        Self { primed: vec![false; sources] }
    }
    /// Fills `out` (interleaved stereo f32) with the sum of all queues.
    #[cfg(test)]
    fn mix(&mut self, queues: &[Queue], out: &mut [f32]) {
        self.mix_into(queues, out, None);
    }
    fn mix_into(&mut self, queues: &[Queue], out: &mut [f32], mut stems: Option<Stems>) {
        if let Some(s) = stems.as_mut() {
            for pcm in s.pcm.iter_mut() {
                pcm.clear();
                pcm.resize(out.len(), 0.);
            }
        }
        out.fill(0.);
        for (i, q) in queues.iter().enumerate() {
            let mut q = q.lock().unwrap();
            if !self.primed[i] {
                if q.len() < MIX_PRIME {
                    continue;
                }
                self.primed[i] = true;
            }
            if q.len() > MIX_HIGH {
                let drop = (q.len() - MIX_PRIME) & !1;
                q.drain(..drop);
            }
            let take = out.len().min(q.len()) & !1;
            if let Some(s) = stems.as_mut() {
                let stem = &mut s.pcm[s.of[i]];
                for ((o, t), v) in out.iter_mut().zip(stem.iter_mut()).zip(q.drain(..take)) {
                    *o += v;
                    *t += v;
                }
            } else {
                for (o, v) in out[..take].iter_mut().zip(q.drain(..take)) {
                    *o += v;
                }
            }
            if take < out.len() {
                self.primed[i] = false; // ran dry: wait for a full jitter buffer again
            }
        }
    }
}
/// How many 48 kHz frames are due, from the wall clock (not from counting timer ticks, which drift).
pub(crate) struct MixPacer {
    start: std::time::Instant,
    emitted: u64,
}
impl MixPacer {
    pub(crate) fn new(start: std::time::Instant) -> Self {
        Self { start, emitted: 0 }
    }
    pub(crate) fn due(&mut self, now: std::time::Instant) -> usize {
        let target = (now.saturating_duration_since(self.start).as_secs_f64() * 48000.0) as u64;
        // after a long stall, catch up at most 200 ms (no burst of stale silence)
        if target > self.emitted + 9600 {
            self.emitted = target - 9600;
        }
        let n = target.saturating_sub(self.emitted);
        self.emitted += n;
        n as usize
    }
}
#[cfg(test)]
mod mixer_tests {
    use super::*;
    fn queue() -> Queue {
        Queue::default()
    }
    #[test]
    fn stems_match_mix_without_leaking_across_sources_or_reusing_stale_bytes() {
        let queues = [queue(), queue(), queue()];
        for (q, v) in queues.iter().zip([0.25, 0.125, 0.5]) {
            q.lock().unwrap().resize(MIX_PRIME, v);
        }
        let mut m = AppMixer::new(3);
        let mut out = vec![0.; MIX_PRIME];
        let mut pcm = [vec![], vec![]];
        m.mix_into(&queues, &mut out, Some(Stems { pcm: &mut pcm, of: &[0, 0, 1] }));
        assert!(out.iter().all(|v| *v == 0.875));
        for (stem, expected) in pcm.iter().zip([0.375f32, 0.5]) {
            assert_eq!(stem.len(), out.len());
            assert!(stem.iter().all(|v| *v == expected));
        }
        m.mix_into(&queues, &mut out, Some(Stems { pcm: &mut pcm, of: &[0, 0, 1] }));
        assert!(pcm.iter().flatten().all(|v| *v == 0.));
    }
    #[test]
    fn jittery_capture_has_no_holes_after_priming() {
        let q = queue();
        let qs = vec![q.clone()];
        let mut m = AppMixer::new(1);
        let mut out = vec![0f32; 960]; // 10 ms pulls
        let mut zeros_after_start = 0;
        let mut started = false;
        // producer: 10 ms per step on average, delivered in uneven bursts
        let pattern = [0usize, 2, 1, 0, 2, 1, 1, 0, 3, 0];
        for step in 0..2000 {
            let packets = pattern[step % pattern.len()];
            {
                let mut g = q.lock().unwrap();
                for _ in 0..packets * 960 {
                    g.push_back(1.0);
                }
            }
            m.mix(&qs, &mut out);
            for v in &out {
                if *v != 0.0 {
                    started = true;
                } else if started {
                    zeros_after_start += 1;
                }
            }
        }
        assert!(started);
        assert_eq!(zeros_after_start, 0, "holes in steady (jittery) audio");
    }
    #[test]
    fn silent_app_contributes_nothing_and_backlog_is_bounded() {
        let a = queue();
        let b = queue(); // never produces
        let mut m = AppMixer::new(2);
        let mut out = vec![0f32; 960];
        for _ in 0..100 {
            {
                let mut g = a.lock().unwrap();
                for _ in 0..1920 {
                    g.push_back(0.5); // twice as fast as consumed
                }
            }
            m.mix(&[a.clone(), b.clone()], &mut out);
        }
        assert!(a.lock().unwrap().len() <= MIX_HIGH + 1920);
        assert!(out.iter().all(|v| *v == 0.5));
    }
    #[test]
    fn pacer_follows_wall_clock() {
        let t0 = std::time::Instant::now();
        let mut p = MixPacer::new(t0);
        let mut total = 0;
        for ms in [7u64, 21, 30, 52, 60, 100] {
            total += p.due(t0 + Duration::from_millis(ms));
        }
        assert_eq!(total, 4800); // exactly 100 ms regardless of tick spacing
        assert_eq!(p.due(t0 + Duration::from_secs(5)), 9600); // stall: capped catch-up
    }
}
