//! The router's real sources: what one program plays, and everything an output plays.
use super::{push, Backend, ProcessId, Queue, Source};
use crate::{
    aac::Resampler,
    options::DeviceChoice,
    sessions,
    stream::{Apartment, CaptureStream, ProcessLoopbackMode, Target},
    Result,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};

pub(super) struct Os {
    /// The output whose sound is "everything the PC plays".
    pub(super) device: DeviceChoice,
}
pub(super) struct Capture {
    stream: CaptureStream,
    peak: Arc<AtomicU32>,
}
impl Backend for Os {
    type Live = Capture;
    type Scope = Apartment;
    fn enter(&mut self) -> Result<Apartment> {
        Apartment::mta()
    }
    fn process(&mut self, pid: u32) -> Option<ProcessId> {
        sessions::process_created(pid).map(|created| ProcessId { pid, created })
    }
    fn find(&mut self, exe: &str) -> Option<u32> {
        sessions::find_process(exe)
    }
    fn open(&mut self, source: Source, gain: f32, queue: &Queue) -> Result<Capture> {
        let peak = Arc::new(AtomicU32::new(0));
        let meter = peak.clone();
        let queue = queue.clone();
        match source {
            Source::Process(p) => {
                let c = CaptureStream::start(Target::Process(p.pid, ProcessLoopbackMode::IncludeTree), move |b, _| {
                    let mut max = 0f32;
                    push(
                        &queue,
                        b.as_chunks::<4>().0.iter().map(|b| {
                            let v = f32::from_le_bytes(*b);
                            max = max.max(v.abs());
                            v * gain
                        }),
                    );
                    meter.fetch_max(max.to_bits(), Ordering::Relaxed);
                })?;
                Ok(Capture { stream: c, peak })
            }
            Source::System => {
                let mut resampler: Option<Resampler> = None;
                let c = CaptureStream::start(Target::Render(self.device.clone()), move |b, f| {
                    if f.is_float && f.sample_rate == 48000 && f.channels == 2 {
                        push(&queue, b.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b) * gain));
                        return;
                    }
                    if resampler.as_ref().is_none_or(|r| r.format != f) {
                        resampler = Resampler::new(f)
                            .map_err(|e| log::warn!("[WasapiAudioSource] system audio format {f:?}: {e}"))
                            .ok();
                    }
                    if let Some(r) = &mut resampler {
                        if let Ok(n) = r.convert(b) {
                            push(&queue, r.samples(n).flatten().map(|v| v * gain));
                        }
                    }
                })?;
                Ok(Capture { stream: c, peak })
            }
        }
    }
    fn heard(&mut self, live: &Capture) -> f32 {
        f32::from_bits(live.peak.swap(0, Ordering::Relaxed))
    }
    fn reopen(&mut self, live: &Capture) {
        live.stream.reopen.store(true, Ordering::Release);
    }
    fn system_peaks(&mut self) -> Option<HashMap<u32, f32>> {
        sessions::render_peaks().ok()
    }
}
