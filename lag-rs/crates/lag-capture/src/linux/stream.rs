//! Frames of the screen from PipeWire. The other program (the desktop) offers DMA-BUF: the picture stays on the
//! card, only its descriptor comes over. Where the card or the desktop cannot share, the frames come in memory.
use super::{
    gl::{fourcc, Device, Plane, Texture, MODIFIER_INVALID},
    pod::{self, Is, Value, DONT_FIXATE, MANDATORY},
};
use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_void, CStr},
    os::fd::{IntoRawFd, OwnedFd},
    ptr,
};

type Handle = *mut c_void;
lag_ffi::library! {
    struct Pw = c"libpipewire-0.3.so.0" {
        fn pw_init(argc: *mut c_int, argv: *mut c_void);
        fn pw_thread_loop_new(name: *const c_char, props: *const c_void) -> Handle;
        fn pw_thread_loop_get_loop(l: Handle) -> Handle;
        fn pw_thread_loop_start(l: Handle) -> c_int;
        fn pw_thread_loop_stop(l: Handle);
        fn pw_thread_loop_destroy(l: Handle);
        fn pw_context_new(l: Handle, props: Handle, extra: usize) -> Handle;
        fn pw_context_destroy(c: Handle);
        fn pw_context_connect(c: Handle, props: Handle, extra: usize) -> Handle;
        fn pw_context_connect_fd(c: Handle, fd: c_int, props: Handle, extra: usize) -> Handle;
        fn pw_core_disconnect(core: Handle) -> c_int;
        fn pw_properties_new_string(text: *const c_char) -> Handle;
        fn pw_stream_new(core: Handle, name: *const c_char, props: Handle) -> Handle;
        fn pw_stream_add_listener(s: Handle, hook: *mut Hook, events: *const Events, data: *mut c_void);
        fn pw_stream_connect(s: Handle, direction: c_int, target: u32, flags: c_int, params: *const *const u64, n: u32) -> c_int;
        fn pw_stream_update_params(s: Handle, params: *const *const u64, n: u32) -> c_int;
        fn pw_stream_dequeue_buffer(s: Handle) -> *mut PwBuffer;
        fn pw_stream_queue_buffer(s: Handle, b: *mut PwBuffer) -> c_int;
        fn pw_stream_destroy(s: Handle);
    }
}
type Hook = [usize; 6];
#[repr(C)]
struct Events {
    version: u32,
    destroy: usize,
    state_changed: unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char),
    control_info: usize,
    io_changed: usize,
    param_changed: unsafe extern "C" fn(*mut c_void, u32, *const u8),
    add_buffer: usize,
    remove_buffer: unsafe extern "C" fn(*mut c_void, *mut PwBuffer),
    process: unsafe extern "C" fn(*mut c_void),
    drained: usize,
    command: usize,
    trigger_done: usize,
}
#[repr(C)]
struct PwBuffer {
    buffer: *const Buffer,
}
#[repr(C)]
struct Buffer {
    metas_count: u32,
    datas_count: u32,
    metas: *const Meta,
    datas: *const Data,
}
#[repr(C)]
struct Meta {
    kind: u32,
    size: u32,
    data: *const c_void,
}
#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    size: u32,
    data: *const u8,
    chunk: *const Chunk,
}
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}
/// Numbers of spa/param/*.h and spa/buffer/*.h.
mod spa {
    pub const OBJECT_FORMAT: u32 = 262147;
    pub const OBJECT_BUFFERS: u32 = 262148;
    pub const OBJECT_META: u32 = 262149;
    pub const ENUM_FORMAT: u32 = 3;
    pub const FORMAT: u32 = 4;
    pub const BUFFERS: u32 = 5;
    pub const META: u32 = 6;
    pub const MEDIA_TYPE: u32 = 1;
    pub const MEDIA_SUBTYPE: u32 = 2;
    pub const VIDEO_FORMAT: u32 = 131073;
    pub const VIDEO_MODIFIER: u32 = 131074;
    pub const VIDEO_SIZE: u32 = 131075;
    pub const VIDEO_FRAMERATE: u32 = 131076;
    pub const VIDEO_MAX_FRAMERATE: u32 = 131077;
    pub const BUFFERS_DATA_TYPE: u32 = 6;
    pub const META_TYPE: u32 = 1;
    pub const META_SIZE: u32 = 2;
    pub const META_HEADER: u32 = 1;
    pub const META_VIDEO_CROP: u32 = 2;
    pub const DATA_MEM_PTR: u32 = 1;
    pub const DATA_MEM_FD: u32 = 2;
    pub const DATA_DMA_BUF: u32 = 3;
    pub const CHUNK_CORRUPTED: i32 = 1;
    pub const HEADER_CORRUPTED: u32 = 2;
}
/// (PipeWire's number, the DRM name of the same bytes, blue first).
const FORMATS: [(u32, u32, bool); 4] = [
    (8, fourcc(b"XR24"), true),   // BGRx
    (12, fourcc(b"AR24"), true),  // BGRA
    (7, fourcc(b"XB24"), false),  // RGBx
    (11, fourcc(b"AB24"), false), // RGBA
];

/// Frames a second, as PipeWire writes them: 60000/1001.
type Rate = (u32, u32);
/// The first question. The answer is the most the screen has to give: its refresh rate.
const ANY_RATE: Rate = (1000, 1);
/// Every picture as it comes; KDE agrees to it, the others know only limits.
const NO_LIMIT: Rate = (0, 1);
/// The same for GNOME, which offers a range that begins with 1/1: PipeWire compares a/b with c/d as a*d with c*b, so
/// this one is equal to every rate, and GNOME keeps no limit whose upper number is 0.
const NO_LIMIT_IN_A_RANGE: Rate = (0, 0);

fn desktop(names: &[&str]) -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| names.contains(&d)))
}

/// What to ask of a screen of `screen` frames a second, when `fps` of them are recorded; None = leave it as it is.
///
/// GNOME drops a frame that comes a hair earlier than the agreed rate allows, and hands over the next one. At the
/// screen's own rate that is a matter of microseconds: a screen of 120 Hz gave 80 uneven frames. So every second (third,
/// fourth…) frame of the screen is asked for, with the limit half way between two of them: 60 even ones. With nothing to
/// spare there must be no limit: a screen of 60 Hz gave 46 frames of its 60.
fn every_nth(screen: Rate, fps: i32) -> Option<Rate> {
    let hz = f64::from(screen.0) / f64::from(screen.1.max(1));
    if fps <= 0 || hz < 1.0 {
        return None;
    }
    let fps = f64::from(fps);
    if hz >= f64::from(ANY_RATE.0) {
        return Some((fps as u32 * 2, 1)); // it did not say; as on Windows, twice as many to choose from
    }
    let nth = (hz / fps + 0.05).floor();
    Some(if nth < 2.0 { NO_LIMIT_IN_A_RANGE } else { ((hz / (nth - 0.5) * 1000.0).round() as u32, 1000) })
}

/// The same for the other desktops. They keep the limit with a clock of their own, whatever the screen's frames do: KDE
/// lost two or three of 60 frames with a limit of 60, Hyprland every third one with 80. So twice as many as are
/// recorded, to choose from, and when a screen does not promise that much, all of them.
fn twice(screen: Rate, fps: i32) -> Option<Rate> {
    let hz = f64::from(screen.0) / f64::from(screen.1.max(1));
    let twice = u32::try_from(fps).ok().filter(|f| *f > 0 && hz >= 1.0)? * 2;
    Some(match hz / f64::from(twice) {
        more if more >= 1.0 => (twice, 1),
        same if same > 0.95 => screen, // 119.88 Hz
        _ => NO_LIMIT,
    })
}

/// What we take, the best first: pictures shared on the card, unless in one of the `refused` layouts, then frames in
/// memory. `refused` = None: nothing shared at all.
fn offers(device: &Device, refused: Option<&[u64]>, most: Rate) -> Vec<Vec<u64>> {
    let common = |format: Is, modifier: Option<Is>, limit: Option<Rate>| {
        let mut list = vec![
            (spa::MEDIA_TYPE, 0, Is::Exactly(Value::Id(2))),    // video
            (spa::MEDIA_SUBTYPE, 0, Is::Exactly(Value::Id(1))), // raw
            (spa::VIDEO_FORMAT, 0, format),
        ];
        list.extend(modifier.map(|m| (spa::VIDEO_MODIFIER, MANDATORY | DONT_FIXATE, m)));
        let size = |w, h| Value::Rectangle(w, h);
        list.push((spa::VIDEO_SIZE, 0, Is::Between(size(1920, 1080), size(1, 1), size(16384, 16384))));
        let rate = |n| Value::Fraction(n, 1);
        // 0 = "whenever something changes", which is what screens do
        list.push((spa::VIDEO_FRAMERATE, 0, Is::Between(rate(60), rate(0), rate(1000))));
        match limit {
            Some((0, d)) => list.push((spa::VIDEO_MAX_FRAMERATE, 0, Is::Exactly(Value::Fraction(0, d)))),
            Some((n, d)) => {
                let most = Value::Fraction(n, d);
                list.push((spa::VIDEO_MAX_FRAMERATE, 0, Is::Between(most, rate(1), most)));
            }
            None => {} // a sender with one fixed rate
        }
        pod::object(spa::OBJECT_FORMAT, spa::ENUM_FORMAT, &list)
    };
    // whoever does not take the odd one gets the first question again
    let limits = if most == NO_LIMIT_IN_A_RANGE { vec![most, ANY_RATE] } else { vec![most] };
    let mut all = Vec::new();
    for (id, drm, _) in FORMATS.into_iter().filter(|_| refused.is_some()) {
        let mut modifiers = device.modifiers(drm);
        if !modifiers.contains(&MODIFIER_INVALID) {
            modifiers.push(MODIFIER_INVALID);
        }
        modifiers.retain(|m| !refused.is_some_and(|r| r.contains(m)));
        if modifiers.is_empty() {
            continue;
        }
        let modifiers: Vec<_> = modifiers.into_iter().map(|m| Value::Long(m as i64)).collect();
        let shared =
            |limit: &Rate| common(Is::Exactly(Value::Id(id)), Some(Is::OneOf(modifiers.clone())), Some(*limit));
        all.extend(limits.iter().map(shared));
    }
    let any = || Is::OneOf(FORMATS.map(|f| Value::Id(f.0)).to_vec());
    all.extend(limits.into_iter().map(Some).chain([None]).map(|limit| common(any(), None, limit)));
    all
}

/// The agreed kind of picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Agreed {
    drm: u32,
    bgr: bool,
    width: u32,
    height: u32,
    /// Shared pictures; None = frames in memory.
    modifier: Option<u64>,
    /// The most frames a second it sends; 0 = whatever comes.
    most: Rate,
}
fn agreed(pod: &[u8]) -> Option<Agreed> {
    let all = pod::properties(pod);
    let find = |key| all.iter().find(|p| p.0 == key).map(|p| p.2);
    let Some(Value::Id(id)) = find(spa::VIDEO_FORMAT) else { return None };
    let (_, drm, bgr) = *FORMATS.iter().find(|f| f.0 == id)?;
    let Some(Value::Rectangle(width, height)) = find(spa::VIDEO_SIZE) else { return None };
    let modifier = match find(spa::VIDEO_MODIFIER) {
        Some(Value::Long(m)) => Some(m as u64),
        _ => None,
    };
    let most = match find(spa::VIDEO_MAX_FRAMERATE) {
        Some(Value::Fraction(n, d)) => (n, d),
        _ => (0, 1),
    };
    (width > 0 && height > 0).then_some(Agreed { drm, bgr, width, height, modifier, most })
}

pub type FrameSink = Box<dyn FnMut(&Texture) + Send>;
struct Inner {
    pw: &'static Pw,
    stream: Handle,
    device: Device,
    /// How many frames a second are recorded.
    fps: i32,
    /// The limit we ask for, and whether it is still to be sent.
    most: Rate,
    ask: bool,
    /// GNOME's kind of limit (`every_nth`).
    gnome: bool,
    agreed: Option<Agreed>,
    /// Shared pictures by their buffer: the same few come again and again.
    shared: HashMap<usize, Texture>,
    /// Frames in memory go through this one.
    copy: Option<Texture>,
    /// The layouts of shared pictures the card did not take; None = it takes none.
    refused: Option<Vec<u64>>,
    on_frame: FrameSink,
    on_closed: Box<dyn Fn() + Send + Sync>,
    /// How often buffers came with nothing in them (`process`).
    unfilled: u32,
    failed: bool,
    said: bool,
}
impl Inner {
    unsafe fn update(&self, pods: &[Vec<u64>]) {
        let list: Vec<_> = pods.iter().map(|p| p.as_ptr()).collect();
        (self.pw.pw_stream_update_params)(self.stream, list.as_ptr(), list.len() as u32);
    }
    unsafe fn format(&mut self, pod: &[u8]) {
        self.shared.clear();
        self.copy = None;
        self.agreed = agreed(pod);
        let Some(a) = self.agreed else {
            log::info!("[PipeWire] a format Lag does not know");
            return;
        };
        let how = if a.modifier.is_some() { "shared on the card" } else { "in memory" };
        log::info!("[PipeWire] {}x{} frames, {how}, at most {}/{} a second.", a.width, a.height, a.most.0, a.most.1);
        // our own limit comes back as the answer to it; anything else is the screen's rate, also after it was changed
        if a.most != self.most {
            let wanted = if self.gnome { every_nth } else { twice };
            if let Some(most) = wanted(a.most, self.fps).filter(|m| *m != self.most) {
                // no question for what is agreed already: Hyprland's portal counts them (see `refuse`)
                (self.most, self.ask) = (most, self.ask || most != a.most);
            }
        }
        let kinds = match a.modifier {
            Some(_) => 1 << spa::DATA_DMA_BUF,
            None => 1 << spa::DATA_MEM_FD | 1 << spa::DATA_MEM_PTR,
        };
        let meta = |kind, size| {
            let kind = (spa::META_TYPE, 0, Is::Exactly(Value::Id(kind)));
            pod::object(spa::OBJECT_META, spa::META, &[kind, (spa::META_SIZE, 0, Is::Exactly(Value::Int(size)))])
        };
        self.update(&[
            pod::object(spa::OBJECT_BUFFERS, spa::BUFFERS, &[(spa::BUFFERS_DATA_TYPE, 0, Is::AnyBits(kinds))]),
            meta(spa::META_HEADER, 32),
            meta(spa::META_VIDEO_CROP, 16),
        ]);
    }
    /// The card did not take a shared picture that came in `given` parts: another layout, and only when there is
    /// none left, frames in memory.
    ///
    /// Hyprland's portal picks Intel's compressed layout of three parts, hands over one of them, and after the second
    /// question it gives up sharing. So all the layouts of more parts are refused at once.
    fn refuse(&mut self, drm: u32, modifier: u64, given: usize) {
        let Some(refused) = &mut self.refused else { return };
        if refused.contains(&modifier) {
            return; // an old frame; the new question is on its way
        }
        self.ask = true;
        if modifier == MODIFIER_INVALID || refused.len() > 64 {
            log::info!("[PipeWire] asking for frames in memory instead.");
            self.refused = None;
            return;
        }
        log::info!("[PipeWire] asking for another layout.");
        refused.push(modifier);
        if self.device.parts(drm, modifier) > given {
            refused.extend(self.device.layouts_over(drm, given).into_iter().filter(|m| *m != modifier));
        }
    }
    unsafe fn process(&mut self) {
        // only the newest picture counts
        let mut newest: *mut PwBuffer = ptr::null_mut();
        loop {
            let next = (self.pw.pw_stream_dequeue_buffer)(self.stream);
            if next.is_null() {
                break;
            }
            if !newest.is_null() {
                (self.pw.pw_stream_queue_buffer)(self.stream, newest);
            }
            newest = next;
        }
        if newest.is_null() {
            return;
        }
        let buffer = &*(*newest).buffer;
        if buffer.datas_count > 0 && !(spa::DATA_MEM_PTR..=spa::DATA_DMA_BUF).contains(&(*buffer.datas).kind) {
            // PipeWire 1.0 (Ubuntu 24.04), every second or third time a stream is agreed upon anew: the buffers reach us
            // before the desktop has put memory into them, and stay so. Agreed once more, from the first question on.
            if !self.ask && self.most != ANY_RATE && self.unfilled < 10 {
                log::info!("[PipeWire] buffers with nothing in them: asking again.");
                self.unfilled += 1;
                (self.most, self.ask) = (ANY_RATE, true);
            }
        } else if let Err(e) = self.picture(newest) {
            if !std::mem::replace(&mut self.said, true) {
                log::info!("[PipeWire] frame: {e}");
            }
            if let Some((drm, modifier)) = self.agreed.and_then(|a| Some((a.drm, a.modifier?))) {
                self.refuse(drm, modifier, (*(*newest).buffer).datas_count as usize);
            }
        }
        (self.pw.pw_stream_queue_buffer)(self.stream, newest);
        if std::mem::take(&mut self.ask) {
            self.update(&offers(&self.device, self.refused.as_deref(), self.most));
        }
    }
    unsafe fn picture(&mut self, from: *mut PwBuffer) -> Result<(), String> {
        let Some(a) = self.agreed else { return Ok(()) };
        let buffer = &*(*from).buffer;
        if buffer.datas_count == 0 {
            return Ok(());
        }
        let datas = std::slice::from_raw_parts(buffer.datas, buffer.datas_count.min(4) as usize);
        let metas = match buffer.metas_count {
            0 => &[][..],
            n => std::slice::from_raw_parts(buffer.metas, n as usize),
        };
        let meta = |kind, size| metas.iter().find(|m| m.kind == kind && m.size >= size && !m.data.is_null());
        // a buffer may carry only news of the pointer, or a picture that was not finished
        let first = &*datas[0].chunk;
        let spoilt = meta(spa::META_HEADER, 32).is_some_and(|m| *m.data.cast::<u32>() & spa::HEADER_CORRUPTED != 0);
        if first.size == 0 || first.flags & spa::CHUNK_CORRUPTED != 0 || spoilt {
            return Ok(());
        }
        let crop = meta(spa::META_VIDEO_CROP, 16).map(|m| *m.data.cast::<[i32; 4]>());
        let texture = if let (Some(modifier), spa::DATA_DMA_BUF) = (a.modifier, datas[0].kind) {
            match self.shared.entry(from as usize) {
                std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
                std::collections::hash_map::Entry::Vacant(new) => {
                    let plane = |d: &Data| {
                        let chunk = &*d.chunk;
                        Plane { fd: d.fd as i32, offset: chunk.offset, pitch: chunk.stride as u32 }
                    };
                    let planes: Vec<_> = datas.iter().map(plane).collect();
                    new.insert(Texture::import(&self.device, (a.width, a.height), a.drm, modifier, &planes)?)
                }
            }
        } else {
            let d = &datas[0];
            if d.data.is_null() {
                return Err("a frame without its memory".into());
            }
            let offset = first.offset.min(d.size) as usize;
            let len = (first.size as usize).min(d.size as usize - offset);
            let pixels = std::slice::from_raw_parts(d.data.add(offset), len);
            if self.copy.is_none() {
                self.copy = Some(Texture::new(&self.device, a.width, a.height)?);
            }
            let copy = self.copy.as_mut().expect("made above");
            copy.upload(pixels, first.stride.max(0) as usize, a.bgr)?;
            copy
        };
        texture.show(crop);
        (self.on_frame)(texture);
        Ok(())
    }
}

/// PipeWire is installed.
pub fn is_available() -> bool {
    Pw::get().is_ok()
}

/// A running stream; frames are delivered on its own thread. Stops when dropped.
pub struct Stream {
    pw: &'static Pw,
    thread: Handle,
    context: Handle,
    core: Handle,
    inner: *mut Inner,
    hook: Box<Hook>,
}
// SAFETY: everything is used only by its thread, or after that thread was stopped.
unsafe impl Send for Stream {}
// SAFETY: a shared reference can do nothing with it.
unsafe impl Sync for Stream {}

const EVENTS: Events = {
    unsafe extern "C" fn state(data: *mut c_void, _old: c_int, new: c_int, error: *const c_char) {
        let inner = &mut *data.cast::<Inner>();
        if new <= 0 && !std::mem::replace(&mut inner.failed, true) {
            let why = if error.is_null() { "closed".into() } else { CStr::from_ptr(error).to_string_lossy() };
            log::info!("[PipeWire] the stream ended: {why}");
            (inner.on_closed)();
        }
    }
    unsafe extern "C" fn param(data: *mut c_void, id: u32, pod: *const u8) {
        if id == spa::FORMAT && !pod.is_null() {
            let size = 8 + *pod.cast::<u32>() as usize;
            (*data.cast::<Inner>()).format(std::slice::from_raw_parts(pod, size));
        }
    }
    unsafe extern "C" fn removed(data: *mut c_void, buffer: *mut PwBuffer) {
        (*data.cast::<Inner>()).shared.remove(&(buffer as usize));
    }
    unsafe extern "C" fn process(data: *mut c_void) {
        (*data.cast::<Inner>()).process();
    }
    Events {
        version: 2,
        destroy: 0,
        state_changed: state,
        control_info: 0,
        io_changed: 0,
        param_changed: param,
        add_buffer: 0,
        remove_buffer: removed,
        process,
        drained: 0,
        command: 0,
        trigger_done: 0,
    }
};
static LISTENER: Events = EVENTS;

impl Stream {
    /// `remote`: the connection the portal opened for us; None = the session's own PipeWire.
    pub fn open(
        device: &Device,
        remote: Option<OwnedFd>,
        node: u32,
        fps: i32,
        on_frame: FrameSink,
        on_closed: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let pw = Pw::get()?;
        let null = ptr::null_mut();
        // SAFETY: the documented order of calls; whatever was made is taken apart by `Drop`.
        unsafe {
            static INIT: std::sync::Once = std::sync::Once::new();
            INIT.call_once(|| (pw.pw_init)(ptr::null_mut(), ptr::null_mut()));
            let thread = (pw.pw_thread_loop_new)(c"LagScreen".as_ptr(), ptr::null());
            if thread.is_null() {
                return Err("PipeWire does not start".into());
            }
            let mut it = Self { pw, thread, context: null, core: null, inner: ptr::null_mut(), hook: Box::default() };
            it.context = (pw.pw_context_new)((pw.pw_thread_loop_get_loop)(thread), null, 0);
            if it.context.is_null() {
                return Err("PipeWire does not start".into());
            }
            it.core = match remote {
                Some(fd) => (pw.pw_context_connect_fd)(it.context, fd.into_raw_fd(), null, 0),
                None => (pw.pw_context_connect)(it.context, null, 0),
            };
            if it.core.is_null() {
                return Err(format!("PipeWire does not answer: {}", std::io::Error::last_os_error()));
            }
            let what = c"media.type=Video media.category=Capture media.role=Screen";
            let stream = (pw.pw_stream_new)(it.core, c"Lag".as_ptr(), (pw.pw_properties_new_string)(what.as_ptr()));
            if stream.is_null() {
                return Err("PipeWire gives no stream".into());
            }
            // its portal hands over one part of a picture, whatever the layout (see `refuse`)
            let refused = if desktop(&["Hyprland"]) { device.layouts_over(fourcc(b"XR24"), 1) } else { Vec::new() };
            it.inner = Box::into_raw(Box::new(Inner {
                pw,
                stream,
                device: device.clone(),
                fps,
                most: ANY_RATE,
                ask: false,
                gnome: desktop(&["GNOME", "Budgie", "Pantheon"]),
                agreed: None,
                shared: HashMap::new(),
                unfilled: 0,
                copy: None,
                refused: Some(refused.clone()),
                on_frame,
                on_closed,
                failed: false,
                said: false,
            }));
            (pw.pw_stream_add_listener)(stream, &mut *it.hook, &LISTENER, it.inner.cast());
            let offers = offers(device, Some(&refused), ANY_RATE);
            let list: Vec<_> = offers.iter().map(|p| p.as_ptr()).collect();
            const AUTOCONNECT: c_int = 1;
            const MAP_BUFFERS: c_int = 4;
            let flags = AUTOCONNECT | MAP_BUFFERS;
            let r = (pw.pw_stream_connect)(stream, 0, node, flags, list.as_ptr(), list.len() as u32);
            if r < 0 || (pw.pw_thread_loop_start)(thread) < 0 {
                return Err(format!("the screen's stream does not open ({r})"));
            }
            Ok(it)
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: after `stop` nothing runs any more; then in the reverse order of making.
        unsafe {
            (self.pw.pw_thread_loop_stop)(self.thread);
            if !self.inner.is_null() {
                (*self.inner).failed = true; // the end we make ourselves is no news
                (self.pw.pw_stream_destroy)((*self.inner).stream);
                drop(Box::from_raw(self.inner));
            }
            if !self.core.is_null() {
                (self.pw.pw_core_disconnect)(self.core);
            }
            if !self.context.is_null() {
                (self.pw.pw_context_destroy)(self.context);
            }
            (self.pw.pw_thread_loop_destroy)(self.thread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_structures_are_pipewires() {
        // sizes and offsets printed by a C program from PipeWire 1.6's headers
        assert_eq!((size_of::<Events>(), size_of::<Hook>()), (96, 48));
        assert_eq!(std::mem::offset_of!(Events, param_changed), 40);
        assert_eq!(std::mem::offset_of!(Events, remove_buffer), 56);
        assert_eq!(std::mem::offset_of!(Events, process), 64);
        assert_eq!((size_of::<Buffer>(), size_of::<Meta>(), size_of::<Data>(), size_of::<Chunk>()), (24, 16, 40, 16));
        assert_eq!(std::mem::offset_of!(Data, chunk), 32);
    }
    #[test]
    fn the_others_are_asked_for_twice_as_many() {
        assert_eq!(twice((120, 1), 60), Some((120, 1)));
        assert_eq!(twice((119, 1), 60), Some((119, 1)));
        assert_eq!(twice((240, 1), 60), Some((120, 1)));
        assert_eq!(twice((60, 1), 60), Some(NO_LIMIT));
        assert_eq!(twice((60, 1), 30), Some((60, 1)));
        assert_eq!(twice(NO_LIMIT, 60), None);
    }
    #[test]
    fn a_fast_screen_gives_every_nth_frame() {
        // (the screen, what is recorded) -> how many of the screen's frames pass the limit
        let passed = |hz: f64, fps| {
            let screen = ((hz * 1000.0) as u32, 1000);
            every_nth(screen, fps).map(|(n, d)| (f64::from(d) / f64::from(n) * hz).ceil())
        };
        assert_eq!(passed(120.0, 60), Some(2.0));
        assert_eq!(passed(119.88, 60), Some(2.0));
        assert_eq!(passed(144.0, 60), Some(2.0));
        assert_eq!(passed(165.0, 30), Some(5.0));
        assert_eq!(passed(240.0, 60), Some(4.0));
        // nothing to spare: all of them
        assert_eq!(every_nth((60, 1), 60), Some(NO_LIMIT_IN_A_RANGE));
        assert_eq!(every_nth((59951, 1000), 60), Some(NO_LIMIT_IN_A_RANGE));
        assert_eq!(every_nth((75, 1), 60), Some(NO_LIMIT_IN_A_RANGE));
        assert_eq!(every_nth((120, 1), 120), Some(NO_LIMIT_IN_A_RANGE));
        assert_eq!(every_nth(NO_LIMIT_IN_A_RANGE, 60), None);
        // the limit lies well between two frames, never on one: 12.5 ms between 8.3 and 16.7
        assert_eq!(every_nth((120, 1), 60), Some((80000, 1000)));
        // a desktop that does not tell its rate, or has none
        assert_eq!(every_nth(ANY_RATE, 60), Some((120, 1)));
        assert_eq!(every_nth((0, 1), 60), None);
    }
    #[test]
    fn a_format_is_understood() {
        let bytes = |p: Vec<u64>| p.iter().flat_map(|w| w.to_ne_bytes()).collect::<Vec<u8>>();
        let mut list = vec![
            (spa::VIDEO_FORMAT, 0, Is::Exactly(Value::Id(8))),
            (spa::VIDEO_SIZE, 0, Is::Exactly(Value::Rectangle(3440, 1440))),
        ];
        let read = |list: &[_]| agreed(&bytes(pod::object(spa::OBJECT_FORMAT, spa::FORMAT, list)));
        let memory =
            Agreed { drm: fourcc(b"XR24"), bgr: true, width: 3440, height: 1440, modifier: None, most: (0, 1) };
        assert_eq!(read(&list), Some(memory));
        list.push((spa::VIDEO_MODIFIER, 0, Is::Exactly(Value::Long(MODIFIER_INVALID as i64))));
        assert_eq!(read(&list), Some(Agreed { modifier: Some(MODIFIER_INVALID), ..memory }));
        list.push((spa::VIDEO_MAX_FRAMERATE, 0, Is::Exactly(Value::Fraction(120, 1))));
        assert_eq!(read(&list).map(|a| a.most), Some((120, 1)));
        list[0].2 = Is::Exactly(Value::Id(99));
        assert_eq!(read(&list), None);
    }
}
