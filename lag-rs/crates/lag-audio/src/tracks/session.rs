//! The recording's sound while it runs: the sources feed the tracks, a timer fills the silence.
use super::{AudioTracks, TrackPacket};
use crate::{PcmFormat, Result};
use std::sync::{Arc, Mutex, OnceLock};

type Sink = Arc<dyn Fn(TrackPacket) + Send + Sync>;
/// Optional engine wiring: raw source, shared QPC clock, lazy mic and 100ms silence timer.
pub struct AudioSession {
    source: crate::AudioSource,
    tracks: Arc<OnceLock<AudioTracks>>,
    clock: Arc<crate::clock::EngineClock>,
    sink: Sink,
    stop: crossbeam_channel::Sender<()>,
    pump: Option<std::thread::JoinHandle<()>>,
    // Serialize encode + publication, so concurrent pump/mic/system callers cannot reorder packets.
    publish: Arc<Mutex<()>>,
}
impl AudioSession {
    pub fn start(
        options: crate::AudioSourceOptions,
        controls: Arc<crate::AudioControls>,
        separate: bool,
        clock: Arc<crate::clock::EngineClock>,
        sink: impl Fn(TrackPacket) + Send + Sync + 'static,
    ) -> Result<Self> {
        let tracks = Arc::new(OnceLock::<AudioTracks>::new());
        let sink: Sink = Arc::new(sink);
        let publish = Arc::new(Mutex::new(()));
        let t = tracks.clone();
        let c = clock.clone();
        let s = sink.clone();
        let order = publish.clone();
        let system = Arc::new(move |b: &[u8], _: PcmFormat| {
            let _order = order.lock().unwrap();
            if c.is_paused() {
                return;
            }
            if let Some(t) = t.get() {
                dispatch(t.encode_system(b, c.engine_now_us()), &s);
            }
        });
        let t = tracks.clone();
        let c = clock.clone();
        let s = sink.clone();
        let order = publish.clone();
        let mic = Arc::new(move |b: &[u8], f: PcmFormat| {
            let _order = order.lock().unwrap();
            if c.is_paused() {
                return;
            }
            if let Some(t) = t.get() {
                dispatch(t.encode_mic(b, f, c.engine_now_us()), &s);
            }
        });
        let t = tracks.clone();
        let c = clock.clone();
        let s = sink.clone();
        let order = publish.clone();
        let split: crate::source::SplitCallback = Arc::new(move |mix, game, discord| {
            let _order = order.lock().unwrap();
            if !c.is_paused() {
                if let Some(t) = t.get() {
                    dispatch(t.encode_split(mix, game, discord, c.engine_now_us()), &s);
                }
            }
        });
        let source = crate::AudioSource::start_split(options, controls, system, mic, separate.then_some(split))?;
        let mut encoders = AudioTracks::new(source.game_format(), separate)?;
        if source.split {
            encoders.split_game_discord()?;
        }
        let _ = tracks.set(encoders);
        let (stop, rx) = crossbeam_channel::bounded(1);
        let t = tracks.clone();
        let c = clock.clone();
        let s = sink.clone();
        let order = publish.clone();
        let pump = std::thread::Builder::new().name("AudioSilencePump".into()).spawn(move || {
            let timer = crossbeam_channel::tick(std::time::Duration::from_millis(100));
            loop {
                crossbeam_channel::select! { recv(rx) -> _ => break, recv(timer) -> _ => {
                    let _order = order.lock().unwrap();
                    dispatch(t.get().unwrap().pump_silence_to(c.engine_now_us()), &s);
                } }
            }
        })?;
        Ok(Self { source, tracks, clock, sink, stop, pump: Some(pump), publish })
    }
    pub fn tracks(&self) -> &AudioTracks {
        self.tracks.get().unwrap()
    }
    pub fn controls(&self) -> Arc<crate::AudioControls> {
        self.source.controls()
    }
    /// The recorded game changed (0 = the desktop): its sound follows, the recording goes on. Never blocks.
    pub fn set_game(&self, pid: u32) {
        self.source.set_game(pid);
    }
    /// Another microphone / output from now on (see `AudioSource::set_devices`). Never blocks.
    pub fn set_devices(&self, microphone: Option<String>, system: Option<String>) {
        self.source.set_devices(microphone, system);
    }
    /// Call immediately before a save so the audio tail reaches the current engine time.
    pub fn pump(&self) {
        let _order = self.publish.lock().unwrap();
        dispatch(self.tracks().pump_silence_to(self.clock.engine_now_us()), &self.sink);
    }
    /// Stops callbacks before flushing. Drop only stops; explicit finish publishes delayed AAC packets.
    pub fn finish(&mut self) -> Result<()> {
        self.stop_workers();
        let _order = self.publish.lock().unwrap();
        for p in self.tracks().flush()? {
            (self.sink)(p);
        }
        Ok(())
    }
    fn stop_workers(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(t) = self.pump.take() {
            let _ = t.join();
        }
        self.source.stop();
    }
}
impl Drop for AudioSession {
    fn drop(&mut self) {
        self.stop_workers();
    }
}
fn dispatch(result: Result<Vec<TrackPacket>>, sink: &Sink) {
    match result {
        Ok(packets) => {
            for p in packets {
                sink(p);
            }
        }
        Err(e) => log::warn!("[VfrReplayEngine] audio pump error: {e}"),
    }
}
