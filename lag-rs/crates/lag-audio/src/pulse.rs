//! Sound on Linux through PulseAudio's client library, which PipeWire serves too (every current desktop): the
//! monitor of an output, the streams of one program, a microphone. What `wasapi.rs` is on Windows.
//!
//! Every capture has its own connection and runs it on its own thread, so nothing here is shared or locked.
use crate::{
    blend::Blend,
    stream::{Ended, ProcessLoopbackMode, Target},
    AudioError, PcmFormat, Result,
};
use std::{
    cell::{Cell, RefCell},
    ffi::{c_char, c_int, c_void, CStr, CString},
    ptr::{null, null_mut},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Only what Lag reads of the structures: the beginnings, checked against the headers by the tests in `sys`.
mod sys {
    use super::*;
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct SampleSpec {
        pub format: c_int,
        pub rate: u32,
        pub channels: u8,
    }
    #[repr(C)]
    pub struct BufferAttr {
        pub maxlength: u32,
        pub tlength: u32,
        pub prebuf: u32,
        pub minreq: u32,
        pub fragsize: u32,
    }
    /// pa_sink_info and pa_source_info begin the same; `other` = the monitor source / the sink it is a monitor of.
    #[repr(C)]
    pub struct DeviceInfo {
        pub name: *const c_char,
        pub index: u32,
        pub description: *const c_char,
        pub spec: SampleSpec,
        pub channel_map: [u32; 33],
        pub owner_module: u32,
        pub volume: [u32; 33],
        pub mute: c_int,
        pub other: u32,
        pub other_name: *const c_char,
    }
    #[repr(C)]
    pub struct SinkInputInfo {
        pub index: u32,
        pub name: *const c_char,
        pub owner_module: u32,
        pub client: u32,
        pub sink: u32,
        pub spec: SampleSpec,
        pub channel_map: [u32; 33],
        pub volume: [u32; 33],
        pub buffer_usec: u64,
        pub sink_usec: u64,
        pub resample_method: *const c_char,
        pub driver: *const c_char,
        pub mute: c_int,
        pub proplist: *mut c_void,
        pub corked: c_int,
    }
    #[repr(C)]
    pub struct ServerInfo {
        pub user_name: *const c_char,
        pub host_name: *const c_char,
        pub server_version: *const c_char,
        pub server_name: *const c_char,
        pub spec: SampleSpec,
        pub default_sink_name: *const c_char,
        pub default_source_name: *const c_char,
    }
    pub type DeviceCallback = unsafe extern "C" fn(*mut c_void, *const DeviceInfo, c_int, *mut c_void);
    pub type InputCallback = unsafe extern "C" fn(*mut c_void, *const SinkInputInfo, c_int, *mut c_void);
    pub type ServerCallback = unsafe extern "C" fn(*mut c_void, *const ServerInfo, *mut c_void);
    pub type EventCallback = unsafe extern "C" fn(*mut c_void, c_int, u32, *mut c_void);

    pub const NONE: u32 = u32::MAX;
    pub const FLOAT32: c_int = 5;
    pub const NOAUTOSPAWN: c_int = 1;
    /// states of a context and of a stream
    pub const CONTEXT_READY: c_int = 4;
    pub const STREAM_READY: c_int = 2;
    pub const DONT_MOVE: c_int = 0x200;
    pub const ADJUST_LATENCY: c_int = 0x2000;
    pub const OPERATION_RUNNING: c_int = 0;
    pub const EVENTS_DEVICES: c_int = 0x01 | 0x02 | 0x80; // sinks, sources, the server (its defaults)
    pub const EVENTS_INPUTS: c_int = 0x04;
    pub const EVENT_KIND: c_int = 0x30;
    pub const EVENT_CHANGE: c_int = 0x10;
    pub const EVENT_WHAT: c_int = 0x0f;
    pub const EVENT_SERVER: c_int = 0x07;

    lag_ffi::library! {
        /// libpulse, looked up at run time.
        pub struct Pulse = c"libpulse.so.0" {
            fn pa_mainloop_new() -> *mut c_void;
            fn pa_mainloop_free(m: *mut c_void);
            fn pa_mainloop_get_api(m: *mut c_void) -> *mut c_void;
            fn pa_mainloop_prepare(m: *mut c_void, timeout: c_int) -> c_int;
            fn pa_mainloop_poll(m: *mut c_void) -> c_int;
            fn pa_mainloop_dispatch(m: *mut c_void) -> c_int;
            fn pa_context_new(api: *mut c_void, name: *const c_char) -> *mut c_void;
            fn pa_context_connect(c: *mut c_void, server: *const c_char, flags: c_int, spawn: *const c_void) -> c_int;
            fn pa_context_disconnect(c: *mut c_void);
            fn pa_context_unref(c: *mut c_void);
            fn pa_context_get_state(c: *mut c_void) -> c_int;
            fn pa_context_errno(c: *mut c_void) -> c_int;
            fn pa_strerror(e: c_int) -> *const c_char;
            fn pa_context_get_sink_info_list(c: *mut c_void, f: DeviceCallback, data: *mut c_void) -> *mut c_void;
            fn pa_context_get_source_info_list(c: *mut c_void, f: DeviceCallback, data: *mut c_void) -> *mut c_void;
            fn pa_context_get_sink_input_info_list(c: *mut c_void, f: InputCallback, data: *mut c_void) -> *mut c_void;
            fn pa_context_get_server_info(c: *mut c_void, f: ServerCallback, data: *mut c_void) -> *mut c_void;
            fn pa_context_set_subscribe_callback(c: *mut c_void, f: EventCallback, data: *mut c_void);
            fn pa_context_subscribe(c: *mut c_void, mask: c_int, f: *const c_void, data: *mut c_void) -> *mut c_void;
            fn pa_operation_get_state(o: *mut c_void) -> c_int;
            fn pa_operation_unref(o: *mut c_void);
            fn pa_proplist_gets(p: *mut c_void, key: *const c_char) -> *const c_char;
            fn pa_stream_new(c: *mut c_void, name: *const c_char, spec: *const SampleSpec, map: *const c_void) -> *mut c_void;
            fn pa_stream_unref(s: *mut c_void);
            fn pa_stream_disconnect(s: *mut c_void) -> c_int;
            fn pa_stream_get_state(s: *mut c_void) -> c_int;
            fn pa_stream_set_monitor_stream(s: *mut c_void, input: u32) -> c_int;
            fn pa_stream_connect_record(s: *mut c_void, device: *const c_char, attr: *const BufferAttr, flags: c_int) -> c_int;
            fn pa_stream_connect_playback(s: *mut c_void, device: *const c_char, attr: *const BufferAttr, flags: c_int, volume: *const c_void, sync: *mut c_void) -> c_int;
            fn pa_stream_peek(s: *mut c_void, data: *mut *const c_void, bytes: *mut usize) -> c_int;
            fn pa_stream_drop(s: *mut c_void) -> c_int;
            fn pa_stream_writable_size(s: *mut c_void) -> usize;
            fn pa_stream_write(s: *mut c_void, data: *const c_void, bytes: usize, free: *const c_void, offset: i64, seek: c_int) -> c_int;
        }
    }

    #[test]
    fn structures_are_laid_out_as_in_the_headers() {
        use std::mem::offset_of;
        assert_eq!(offset_of!(DeviceInfo, description), 16);
        assert_eq!(offset_of!(DeviceInfo, spec), 24);
        assert_eq!(offset_of!(DeviceInfo, owner_module), 168);
        assert_eq!(offset_of!(DeviceInfo, other), 308);
        assert_eq!(offset_of!(DeviceInfo, other_name), 312);
        assert_eq!(offset_of!(SinkInputInfo, sink), 24);
        assert_eq!(offset_of!(SinkInputInfo, spec), 28);
        assert_eq!(offset_of!(SinkInputInfo, proplist), 344);
        assert_eq!(offset_of!(SinkInputInfo, corked), 352);
        assert_eq!(offset_of!(ServerInfo, default_sink_name), 48);
        assert_eq!(size_of::<SampleSpec>(), 12);
    }
}
use sys::Pulse;

/// Nothing to enter on Linux (Windows: the COM apartment of the thread).
pub(crate) struct Apartment;
impl Apartment {
    pub fn mta() -> Result<Self> {
        Ok(Self)
    }
}

unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// An output or an input of the sound server.
#[derive(Clone, Debug)]
pub(crate) struct Device {
    /// Stays the same over restarts; what the settings keep.
    pub name: String,
    pub description: String,
    pub channels: u16,
    pub index: u32,
    /// For an output: where to listen to it. For an input: the output it only repeats ("" = a real microphone).
    pub monitor: String,
}
/// One stream some program plays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Input {
    pub index: u32,
    pub sink: u32,
    pub pid: Option<u32>,
    /// The program inside its Flatpak; its PIDs are not those of the system.
    pub sandbox: Option<String>,
    pub program: String,
    pub application: String,
    pub icon: String,
    pub paused: bool,
}

/// One connection to the sound server, used by the thread that made it.
pub(crate) struct Client {
    lib: &'static Pulse,
    main: *mut c_void,
    context: *mut c_void,
    /// Something that was subscribed to happened. A box of its own: libpulse keeps its address.
    changed: Box<Cell<bool>>,
}
impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: both were made by `connect` and are released once, the loop last.
        unsafe {
            if !self.context.is_null() {
                (self.lib.pa_context_disconnect)(self.context);
                (self.lib.pa_context_unref)(self.context);
            }
            (self.lib.pa_mainloop_free)(self.main);
        }
    }
}
const PATIENCE: Duration = Duration::from_secs(5);
impl Client {
    pub fn connect() -> Result<Self> {
        let lib = Pulse::get().map_err(|e| AudioError(format!("no sound on this system: {e}")))?;
        // SAFETY: calls in the order the library documents; `Drop` releases what was made.
        unsafe {
            let main = (lib.pa_mainloop_new)();
            if main.is_null() {
                return Err(AudioError("no main loop for the sound server".into()));
            }
            let mut client = Self { lib, main, context: null_mut(), changed: Box::default() };
            client.context = (lib.pa_context_new)((lib.pa_mainloop_get_api)(main), c"Lag".as_ptr());
            if client.context.is_null()
                || (lib.pa_context_connect)(client.context, null(), sys::NOAUTOSPAWN, null()) < 0
            {
                return Err(client.error("the sound server"));
            }
            let start = Instant::now();
            while (lib.pa_context_get_state)(client.context) != sys::CONTEXT_READY {
                client.turn(Duration::from_millis(100))?;
                if start.elapsed() > PATIENCE {
                    return Err(AudioError("the sound server does not answer".into()));
                }
            }
            Ok(client)
        }
    }
    fn error(&self, what: &str) -> AudioError {
        if self.context.is_null() {
            return AudioError(what.into());
        }
        // SAFETY: a live context; the text is static.
        unsafe {
            AudioError(format!("{what}: {}", text((self.lib.pa_strerror)((self.lib.pa_context_errno)(self.context)))))
        }
    }
    /// Waits for the server at most this long and handles what it sent. Err = the connection is gone.
    pub fn turn(&self, wait: Duration) -> Result<()> {
        // SAFETY: a live loop, used by one thread only.
        unsafe {
            let ok = (self.lib.pa_mainloop_prepare)(self.main, wait.as_micros() as c_int) >= 0
                && (self.lib.pa_mainloop_poll)(self.main) >= 0
                && (self.lib.pa_mainloop_dispatch)(self.main) >= 0;
            // above "ready" are "failed" and "terminated"
            if !ok || (self.lib.pa_context_get_state)(self.context) > sys::CONTEXT_READY {
                return Err(self.error("the sound server is gone"));
            }
        }
        Ok(())
    }
    fn finish(&self, operation: *mut c_void) -> Result<()> {
        if operation.is_null() {
            return Err(self.error("the sound server refused"));
        }
        let start = Instant::now();
        // SAFETY: an operation of this connection, released once on every way out.
        unsafe {
            let result = loop {
                if (self.lib.pa_operation_get_state)(operation) != sys::OPERATION_RUNNING {
                    break Ok(());
                }
                if start.elapsed() > PATIENCE {
                    // its callback must not come later, into data that is gone: the connection ends
                    (self.lib.pa_context_disconnect)(self.context);
                    break Err(AudioError("the sound server does not answer".into()));
                }
                if let Err(e) = self.turn(Duration::from_millis(100)) {
                    break Err(e);
                }
            };
            (self.lib.pa_operation_unref)(operation);
            result
        }
    }
    fn devices(&self, outputs: bool) -> Result<Vec<Device>> {
        unsafe extern "C" fn add(_: *mut c_void, i: *const sys::DeviceInfo, _: c_int, data: *mut c_void) {
            if let Some(i) = i.as_ref() {
                (*data.cast::<RefCell<Vec<Device>>>()).borrow_mut().push(Device {
                    name: text(i.name),
                    description: text(i.description),
                    channels: u16::from(i.spec.channels),
                    index: i.index,
                    monitor: text(i.other_name),
                });
            }
        }
        let list = RefCell::new(Vec::new());
        // SAFETY: `list` outlives the operation, which `finish` waits for.
        unsafe {
            let get =
                if outputs { self.lib.pa_context_get_sink_info_list } else { self.lib.pa_context_get_source_info_list };
            self.finish(get(self.context, add, (&raw const list).cast_mut().cast()))?;
        }
        Ok(list.into_inner())
    }
    pub fn outputs(&self) -> Result<Vec<Device>> {
        self.devices(true)
    }
    /// Real inputs only, not the monitors of the outputs.
    pub fn microphones(&self) -> Result<Vec<Device>> {
        Ok(self.devices(false)?.into_iter().filter(|d| d.monitor.is_empty()).collect())
    }
    pub fn inputs(&self) -> Result<Vec<Input>> {
        struct List(&'static Pulse, RefCell<Vec<Input>>);
        unsafe extern "C" fn add(_: *mut c_void, i: *const sys::SinkInputInfo, _: c_int, data: *mut c_void) {
            let (Some(i), list) = (i.as_ref(), &*data.cast::<List>()) else { return };
            let get =
                |key: &CStr| Some(text((list.0.pa_proplist_gets)(i.proplist, key.as_ptr()))).filter(|t| !t.is_empty());
            list.1.borrow_mut().push(Input {
                index: i.index,
                sink: i.sink,
                pid: get(c"application.process.id").and_then(|p| p.parse().ok()),
                sandbox: get(c"pipewire.access.portal.app_id"),
                program: get(c"application.process.binary").unwrap_or_default(),
                application: get(c"application.name").unwrap_or_default(),
                icon: get(c"application.icon_name").unwrap_or_default(),
                paused: i.corked != 0,
            });
        }
        let list = List(self.lib, RefCell::default());
        // SAFETY: as in `devices`.
        unsafe {
            self.finish((self.lib.pa_context_get_sink_input_info_list)(
                self.context,
                add,
                (&raw const list).cast_mut().cast(),
            ))?;
        }
        Ok(list.1.into_inner())
    }
    /// The names of the default output and the default input.
    fn defaults(&self) -> Result<(String, String)> {
        unsafe extern "C" fn set(_: *mut c_void, i: *const sys::ServerInfo, data: *mut c_void) {
            if let Some(i) = i.as_ref() {
                *(*data.cast::<RefCell<(String, String)>>()).borrow_mut() =
                    (text(i.default_sink_name), text(i.default_source_name));
            }
        }
        let names = RefCell::default();
        // SAFETY: as in `devices`.
        unsafe {
            self.finish((self.lib.pa_context_get_server_info)(
                self.context,
                set,
                (&raw const names).cast_mut().cast(),
            ))?;
        }
        Ok(names.into_inner())
    }
    /// From now on `changed` tells when devices (or the streams of programs) come, go or change.
    pub fn watch(&self, inputs: bool) -> Result<()> {
        unsafe extern "C" fn event(_: *mut c_void, event: c_int, _: u32, data: *mut c_void) {
            // a device "changes" with every step of its volume: only the server's change (another default) matters
            let what = event & sys::EVENT_WHAT;
            let volume = event & sys::EVENT_KIND == sys::EVENT_CHANGE && what < 2;
            if !volume {
                (*data.cast::<Cell<bool>>()).set(true);
            }
        }
        let _ = sys::EVENT_SERVER;
        let mask = if inputs { sys::EVENTS_INPUTS } else { sys::EVENTS_DEVICES };
        // SAFETY: `changed` lives in its box as long as the connection.
        unsafe {
            (self.lib.pa_context_set_subscribe_callback)(
                self.context,
                event,
                (&raw const *self.changed).cast_mut().cast(),
            );
            self.finish((self.lib.pa_context_subscribe)(self.context, mask, null(), null_mut()))
        }
    }
    pub fn changed(&self) -> bool {
        self.changed.replace(false)
    }
}

/// A stream of ours: recording a device or one stream of a program, or playing.
struct Stream {
    client: Rc<Client>,
    stream: *mut c_void,
}
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: made by `Stream::new`, released once, before its connection (which it holds).
        unsafe {
            (self.client.lib.pa_stream_disconnect)(self.stream);
            (self.client.lib.pa_stream_unref)(self.stream);
        }
    }
}
enum Use<'a> {
    Record(&'a str),
    /// one stream of a program, on the monitor of its output
    Listen(u32, &'a str),
    Play(&'a str),
}
impl Stream {
    fn new(client: &Rc<Client>, name: &CStr, what: Use, format: PcmFormat) -> Result<Self> {
        let lib = client.lib;
        let spec =
            sys::SampleSpec { format: sys::FLOAT32, rate: format.sample_rate, channels: format.channels.min(32) as u8 };
        let bytes = |ms: u32| format.sample_rate * ms / 1000 * format.block_align() as u32;
        // SAFETY: a live connection used by this thread; the structures are copied by the calls.
        unsafe {
            let stream = (lib.pa_stream_new)(client.context, name.as_ptr(), &spec, null());
            if stream.is_null() {
                return Err(client.error("no stream"));
            }
            let s = Self { client: client.clone(), stream };
            let mut attr = sys::BufferAttr {
                maxlength: sys::NONE,
                tlength: sys::NONE,
                prebuf: 0,
                minreq: sys::NONE,
                fragsize: bytes(10),
            };
            let connected = match what {
                Use::Record(device) => {
                    let device = CString::new(device).unwrap_or_default();
                    // it never moves by itself: `pump` looks which device is meant and opens that one
                    (lib.pa_stream_connect_record)(stream, device.as_ptr(), &attr, sys::ADJUST_LATENCY | sys::DONT_MOVE)
                }
                Use::Listen(input, monitor) => {
                    let monitor = CString::new(monitor).unwrap_or_default();
                    (lib.pa_stream_set_monitor_stream)(stream, input);
                    (lib.pa_stream_connect_record)(stream, monitor.as_ptr(), &attr, sys::ADJUST_LATENCY)
                }
                Use::Play(device) => {
                    let device = CString::new(device).unwrap_or_default();
                    attr.tlength = bytes(60);
                    (lib.pa_stream_connect_playback)(
                        stream,
                        device.as_ptr(),
                        &attr,
                        sys::ADJUST_LATENCY,
                        null(),
                        null_mut(),
                    )
                }
            };
            if connected < 0 {
                return Err(client.error("the stream was refused"));
            }
            Ok(s)
        }
    }
    fn wait_ready(&self) -> Result<()> {
        let start = Instant::now();
        while !self.ready()? {
            if start.elapsed() > PATIENCE {
                return Err(AudioError("the stream does not start".into()));
            }
            self.client.turn(Duration::from_millis(50))?;
        }
        Ok(())
    }
    /// Err = it ended (its device or its program is gone).
    fn ready(&self) -> Result<bool> {
        // SAFETY: a live stream.
        match unsafe { (self.client.lib.pa_stream_get_state)(self.stream) } {
            sys::STREAM_READY => Ok(true),
            s if s < sys::STREAM_READY => Ok(false),
            _ => Err(self.client.error("the stream ended")),
        }
    }
    /// The next packet, copied into `buffer`; false = nothing more now.
    fn read(&self, buffer: &mut Vec<u8>) -> Result<bool> {
        let (mut data, mut bytes) = (null(), 0usize);
        // SAFETY: what `peek` returned stays valid until `drop`, and is copied before that.
        unsafe {
            if (self.client.lib.pa_stream_peek)(self.stream, &mut data, &mut bytes) < 0 {
                return Err(self.client.error("reading the stream"));
            }
            if bytes == 0 {
                return Ok(false);
            }
            buffer.clear();
            if data.is_null() {
                buffer.resize(bytes, 0); // a hole in the recording is silence
            } else {
                buffer.extend_from_slice(std::slice::from_raw_parts(data.cast::<u8>(), bytes));
            }
            (self.client.lib.pa_stream_drop)(self.stream);
        }
        Ok(true)
    }
}

/// What a target means now: the name to record, the name to show, its channels.
struct Meant {
    source: String,
    description: String,
    channels: u16,
}
fn meant(client: &Client, target: &Target, say: bool) -> Result<Meant> {
    let (choice, render) = match target {
        Target::Render(c) => (c, true),
        Target::Mic(c) => (c, false),
        Target::Process(..) => unreachable!(),
    };
    let devices = if render { client.outputs()? } else { client.microphones()? };
    let chosen = choice.id().filter(|id| !id.is_empty());
    let found = chosen.as_ref().and_then(|id| devices.iter().find(|d| d.name == *id));
    if let (Some(id), None, true) = (&chosen, found, say) {
        let kind = if render { "output" } else { "microphone" };
        log::warn!("[WasapiAudioSource] chosen {kind} '{id}' unavailable — using the default until it is back.");
    }
    let device = match found {
        Some(d) => d,
        None => {
            let (output, input) = client.defaults()?;
            let name = if render { output } else { input };
            // without any microphone the default input is the monitor of an output: that is no microphone
            devices
                .iter()
                .find(|d| d.name == name)
                .ok_or_else(|| AudioError(if render { "no sound output" } else { "no microphone" }.into()))?
        }
    };
    Ok(Meant {
        source: if render { device.monitor.clone() } else { device.name.clone() },
        description: device.description.clone(),
        channels: device.channels.clamp(1, 2),
    })
}

pub(crate) struct Opened {
    client: Rc<Client>,
    /// None = the streams of a program, which come and go
    stream: Option<Stream>,
    pub format: PcmFormat,
    pub name: String,
    source: String,
    /// how often another device had been chosen when it was opened
    chosen: u32,
}

/// Opens the stream a target means now. `keep`: the format of the first stream; the server converts to it.
pub(crate) fn open(target: &Target, keep: Option<PcmFormat>) -> Result<Opened> {
    // before the device is looked up: a choice made meanwhile counts as a new one
    let chosen = target.changes();
    let client = Rc::new(Client::connect()?);
    if matches!(target, Target::Process(..)) {
        client.watch(true)?;
        return Ok(Opened {
            client,
            stream: None,
            format: PcmFormat::SYSTEM,
            name: String::new(),
            source: String::new(),
            chosen,
        });
    }
    client.watch(false)?;
    let device = meant(&client, target, keep.is_none())?;
    let format = keep.unwrap_or(PcmFormat { channels: device.channels, ..PcmFormat::SYSTEM });
    let stream = Stream::new(&client, c"Lag recording", Use::Record(&device.source), format)?;
    stream.wait_ready()?;
    client.changed();
    Ok(Opened { client, stream: Some(stream), format, name: device.description, source: device.source, chosen })
}

/// Reads one opened stream until Lag stops it, it breaks (Err), or another device is meant now.
pub(crate) fn pump(
    o: &Opened,
    target: &Target,
    flag: &AtomicBool,
    reopen: &AtomicBool,
    buffer: &mut Vec<u8>,
    callback: &mut impl FnMut(&mut [u8], PcmFormat),
) -> Result<Ended> {
    let mut give = |b: &mut [u8]| {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(b, o.format)));
    };
    let Some(stream) = &o.stream else {
        return pump_program(o, target, flag, reopen, buffer, &mut give);
    };
    let mut heard = Instant::now();
    let mut chosen = o.chosen;
    while !flag.load(Ordering::Acquire) {
        o.client.turn(Duration::from_millis(100))?;
        stream.ready()?;
        while stream.read(buffer)? {
            heard = Instant::now();
            give(buffer);
        }
        // a working mic sends packets all the time (silence too): none for a while = it is stuck
        if matches!(target, Target::Mic(_)) && heard.elapsed() > Duration::from_secs(3) {
            return Err(AudioError("the microphone sent nothing for 3 s".into()));
        }
        // another device was chosen, became the default, or the chosen one is back
        let another = target.changes() != chosen;
        if another || o.client.changed() {
            chosen = target.changes();
            if meant(&o.client, target, another).is_ok_and(|d| d.source != o.source) {
                return Ok(Ended::Moved);
            }
        }
    }
    Ok(Ended::Stopped)
}

/// Every stream the program and its children play, as one.
fn pump_program(
    o: &Opened,
    target: &Target,
    flag: &AtomicBool,
    reopen: &AtomicBool,
    buffer: &mut Vec<u8>,
    give: &mut impl FnMut(&mut [u8]),
) -> Result<Ended> {
    let Target::Process(pid, mode) = target else { unreachable!() };
    let include = matches!(mode, ProcessLoopbackMode::IncludeTree);
    let program = crate::sessions::program_name(*pid);
    let mut open: Vec<(Input, Stream)> = Vec::new();
    let mut blend = Blend::default();
    let mut look = true;
    while !flag.load(Ordering::Acquire) {
        if reopen.swap(false, Ordering::AcqRel) {
            return Err(AudioError("asked to open the streams again".into()));
        }
        if look {
            let mut now = o.client.inputs()?;
            now.retain(|i| belongs(i, *pid, program.as_deref()) == include);
            open.retain(|(i, _)| {
                // on another output it is opened again
                let stays = now.iter().any(|n| (n.index, n.sink) == (i.index, i.sink));
                if !stays {
                    blend.close(i.index);
                }
                stays
            });
            let new: Vec<_> = now.into_iter().filter(|n| open.iter().all(|(i, _)| i.index != n.index)).collect();
            if !new.is_empty() {
                let outputs = o.client.outputs()?;
                for input in new {
                    let monitor = outputs.iter().find(|d| d.index == input.sink).map_or("", |d| &d.monitor);
                    match Stream::new(&o.client, c"Lag game sound", Use::Listen(input.index, monitor), o.format) {
                        Ok(s) => {
                            log::info!(
                                "[WasapiAudioSource] pid {pid}: stream {} of '{}' ({}).",
                                input.index,
                                input.application,
                                input.program
                            );
                            blend.open(input.index);
                            open.push((input, s));
                        }
                        Err(e) => log::warn!("[WasapiAudioSource] stream {} of pid {pid}: {e}", input.index),
                    }
                }
            }
        }
        o.client.turn(Duration::from_millis(100))?;
        look = o.client.changed();
        open.retain(|(input, stream)| {
            let mut read = || -> Result<()> {
                if stream.ready()? {
                    while stream.read(buffer)? {
                        blend.add(input.index, buffer.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
                    }
                }
                Ok(())
            };
            let lives = read().is_ok();
            if !lives {
                blend.close(input.index); // the program closed it, or it moved: the event looks again
            }
            lives
        });
        buffer.clear();
        buffer.extend(blend.ready().flat_map(f32::to_le_bytes));
        if !buffer.is_empty() {
            give(buffer);
        }
    }
    Ok(Ended::Stopped)
}

/// Does this stream come from the process `pid` or one of its children? Inside a Flatpak a program does not know
/// its real PID, so there its file name decides.
fn belongs(input: &Input, pid: u32, program: Option<&str>) -> bool {
    match input.pid.filter(|p| input.sandbox.is_none() && crate::sessions::runs(*p, &input.program)) {
        Some(p) => crate::sessions::is_child(p, pid),
        None => program.is_some_and(|name| input.program.eq_ignore_ascii_case(name)),
    }
}

/// Plays what `fill` writes (48 kHz stereo) on an output until `stop` says so: hearing the own microphone in the
/// settings. `ready` is called once it plays.
pub(crate) fn play(
    output: Option<String>,
    ready: impl FnOnce(),
    mut stop: impl FnMut(Duration) -> bool,
    mut fill: impl FnMut(&mut [[f32; 2]]),
) -> Result<()> {
    let client = Rc::new(Client::connect()?);
    let outputs = client.outputs()?;
    let name = match output.filter(|id| outputs.iter().any(|d| d.name == *id)) {
        Some(name) => name,
        None => client.defaults()?.0,
    };
    let stream = Stream::new(&client, c"Lag microphone preview", Use::Play(&name), PcmFormat::SYSTEM)?;
    stream.wait_ready()?;
    ready();
    let mut frames = Vec::new();
    while !stop(Duration::from_millis(10)) {
        client.turn(Duration::ZERO)?;
        stream.ready()?;
        // SAFETY: a live stream; `write` copies the frames (no function to free them is given).
        unsafe {
            let n = (client.lib.pa_stream_writable_size)(stream.stream);
            if n == usize::MAX || n < size_of::<[f32; 2]>() {
                continue;
            }
            frames.clear();
            frames.resize(n / size_of::<[f32; 2]>(), [0.; 2]);
            fill(&mut frames);
            if (client.lib.pa_stream_write)(stream.stream, frames.as_ptr().cast(), size_of_val(&*frames), null(), 0, 0)
                < 0
            {
                return Err(client.error("playing"));
            }
        }
    }
    Ok(())
}
