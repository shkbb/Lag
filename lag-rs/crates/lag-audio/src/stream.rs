//! One captured stream (everything the PC plays, one program, a microphone) on its own thread, the same on every
//! OS: it is opened, read, and opened again when its device is lost or another one is meant. What opens and reads
//! it: `wasapi.rs` on Windows, `pulse.rs` on Linux.
#[cfg(target_os = "linux")]
use crate::pulse as os;
#[cfg(windows)]
use crate::wasapi as os;
use crate::{options::DeviceChoice, AudioError, PcmFormat, Result};
pub(crate) use os::{play, Apartment};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Debug, Clone, Copy)]
pub enum ProcessLoopbackMode {
    IncludeTree,
    ExcludeTree,
}
#[derive(Clone)]
pub(crate) enum Target {
    Render(DeviceChoice),
    Mic(DeviceChoice),
    Process(u32, ProcessLoopbackMode),
}
impl Target {
    pub fn changes(&self) -> u32 {
        match self {
            Target::Render(c) | Target::Mic(c) => c.changes(),
            Target::Process(..) => 0,
        }
    }
}
pub(crate) struct CaptureStream {
    pub format: PcmFormat,
    pub name: String,
    stop: Arc<AtomicBool>,
    pub reopen: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
/// Why one opened stream ended.
pub(crate) enum Ended {
    /// Lag stops the capture
    Stopped,
    /// another device is meant now (Windows' default changed, the chosen one is back)
    Moved,
}

impl CaptureStream {
    /// Starts capturing `target`. Err only when it cannot start at all; after that the stream heals itself: a
    /// device that is lost (a wireless headset reconnecting, a USB mic resetting, Windows' default changing) is
    /// reopened, and the recording goes on with the same format (QA 2026-11-27: a lost stream ended silently and
    /// the track stayed silent until Lag restarted).
    pub fn start(target: Target, callback: impl FnMut(&mut [u8], PcmFormat) + Send + 'static) -> Result<Self> {
        Self::start_as(target, None, callback)
    }
    /// `keep`: the format an earlier stream for the same track had; it is converted to that one.
    pub fn start_as(
        target: Target,
        mut keep: Option<PcmFormat>,
        mut callback: impl FnMut(&mut [u8], PcmFormat) + Send + 'static,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let reopen = Arc::new(AtomicBool::new(false));
        let retry = reopen.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let kind = match target {
            Target::Process(pid, _) => format!("app capture (pid {pid})"),
            Target::Mic(_) => "microphone".to_owned(),
            _ => "system audio".to_owned(),
        };
        let worker = thread::Builder::new()
            .name(match target {
                Target::Process(pid, _) => format!("ProcLoopback{pid}"),
                Target::Mic(_) => "WasapiMic".into(),
                _ => "WasapiLoopback".into(),
            })
            .spawn(move || {
                let _scope = match Apartment::mta() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.try_send(Err(e));
                        return;
                    }
                };
                let mut first = Some(tx);
                let mut buffer = Vec::new();
                let mut said_at: Option<std::time::Instant> = None;
                while !flag.load(Ordering::Acquire) {
                    match os::open(&target, keep) {
                        Ok(o) => {
                            if let Some(tx) = first.take() {
                                let _ = tx.send(Ok((o.format, o.name.clone())));
                            } else {
                                log::info!(
                                    "[WasapiAudioSource] {kind} back{}.",
                                    if o.name.is_empty() { String::new() } else { format!(" on '{}'", o.name) }
                                );
                            }
                            keep = Some(o.format);
                            said_at = None;
                            let ended = os::pump(&o, &target, &flag, &retry, &mut buffer, &mut callback);
                            drop(o);
                            match ended {
                                Ok(Ended::Stopped) => break,
                                Ok(Ended::Moved) => {
                                    log::info!("[WasapiAudioSource] {kind}: another device is meant now — switching.")
                                }
                                Err(e) => log::warn!("[WasapiAudioSource] {kind} lost ({e}) — reopening."),
                            }
                        }
                        Err(e) => {
                            if let Some(tx) = first.take() {
                                let _ = tx.send(Err(e));
                                return;
                            }
                            // not back yet: say so now and then, try again every second
                            if said_at.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
                                log::warn!("[WasapiAudioSource] {kind} still unavailable ({e}) — trying again.");
                                said_at = Some(std::time::Instant::now());
                            }
                            for _ in 0..10 {
                                if flag.load(Ordering::Acquire) {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(100));
                            }
                        }
                    }
                }
            })?;
        match rx.recv_timeout(Duration::from_secs(6)) {
            Ok(Ok((format, name))) => Ok(Self { format, name, stop, reopen, worker: Some(worker) }),
            result => {
                stop.store(true, Ordering::Release);
                let _ = worker.join();
                Err(match result {
                    Ok(Err(e)) => e,
                    _ => AudioError("audio capture setup timed out".into()),
                })
            }
        }
    }
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
impl Drop for CaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}
