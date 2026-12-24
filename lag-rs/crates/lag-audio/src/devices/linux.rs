//! The sound server's outputs and microphones. The id is its lasting name (PipeWire's `node.name`).
use super::AudioDevice;
use crate::{pulse::Client, Result};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::Duration,
};

pub fn enumerate_devices() -> Result<Vec<AudioDevice>> {
    let client = Client::connect()?;
    let device = |d: crate::pulse::Device, is_capture| AudioDevice {
        name: if d.description.is_empty() { d.name.clone() } else { d.description },
        id: d.name,
        is_capture,
    };
    let outputs = client.outputs()?.into_iter().map(|d| device(d, false));
    let microphones = client.microphones()?.into_iter().map(|d| device(d, true));
    Ok(outputs.chain(microphones).collect())
}

pub struct AudioDeviceWatcher {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl AudioDeviceWatcher {
    /// Callback runs on the watcher's thread. Marshal/debounce in the UI subscriber.
    pub fn new(callback: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let worker = std::thread::Builder::new().name("AudioDeviceWatcher".into()).spawn(move || {
            let mut said = false;
            let mut before = false;
            while !flag.load(Ordering::Acquire) {
                let run = || -> Result<()> {
                    let client = Client::connect()?;
                    client.watch(false)?;
                    if std::mem::replace(&mut before, true) {
                        callback(); // the sound server was restarted: its devices may be others
                    }
                    while !flag.load(Ordering::Acquire) {
                        client.turn(Duration::from_millis(250))?;
                        if client.changed() {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&callback));
                        }
                    }
                    Ok(())
                };
                if let Err(e) = { run }() {
                    if !std::mem::replace(&mut said, true) {
                        log::warn!("[AudioDeviceWatcher] {e} — trying again.");
                    }
                    for _ in 0..8 {
                        if flag.load(Ordering::Acquire) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        })?;
        Ok(Self { stop, worker: Some(worker) })
    }
}
impl Drop for AudioDeviceWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
