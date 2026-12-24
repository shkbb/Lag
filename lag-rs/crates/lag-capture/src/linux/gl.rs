//! The graphics card on Linux, the counterpart of `d3d.rs`: an OpenGL ES 3 context without any window (EGL on the
//! card's render node). Frames of the screen come in as DMA-BUF and stay on the card up to the encoder.
use std::{
    cell::RefCell,
    ffi::{c_char, c_int, c_void, CStr},
    fs::File,
    marker::PhantomData,
    ops::Deref,
    os::fd::{AsRawFd, RawFd},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

pub const VENDOR_NVIDIA: u32 = 0x10DE;
pub const VENDOR_AMD: u32 = 0x1002;
pub const VENDOR_INTEL: u32 = 0x8086;

type Handle = *mut c_void;
type Proc = unsafe extern "C" fn();

lag_ffi::library! {
    struct Gbm = c"libgbm.so.1" {
        fn gbm_create_device(fd: c_int) -> Handle;
        fn gbm_device_get_format_modifier_plane_count(device: Handle, format: u32, modifier: u64) -> c_int;
    }
}
lag_ffi::library! {
    #[allow(non_snake_case)]
    struct Egl = c"libEGL.so.1" {
        fn eglGetProcAddress(name: *const c_char) -> Option<Proc>;
        fn eglGetPlatformDisplay(platform: u32, native: Handle, attributes: *const isize) -> Handle;
        fn eglInitialize(display: Handle, major: *mut i32, minor: *mut i32) -> u32;
        fn eglQueryString(display: Handle, name: i32) -> *const c_char;
        fn eglBindAPI(api: u32) -> u32;
        fn eglCreateContext(display: Handle, config: Handle, share: Handle, attributes: *const i32) -> Handle;
        fn eglDestroyContext(display: Handle, context: Handle) -> u32;
        fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> u32;
        fn eglGetError() -> i32;
    }
}
lag_ffi::library! {
    #[allow(non_snake_case)]
    pub(super) struct Gl = c"libGLESv2.so.2" {
        fn glGetString(name: u32) -> *const u8;
        fn glGetError() -> u32;
        fn glGenTextures(n: i32, names: *mut u32);
        fn glDeleteTextures(n: i32, names: *const u32);
        fn glBindTexture(target: u32, name: u32);
        fn glActiveTexture(unit: u32);
        fn glTexParameteri(target: u32, name: u32, value: i32);
        fn glGetTexParameteriv(target: u32, name: u32, value: *mut i32);
        fn glTexStorage2D(target: u32, levels: i32, format: u32, w: i32, h: i32);
        fn glTexSubImage2D(target: u32, level: i32, x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, data: *const c_void);
        fn glPixelStorei(name: u32, value: i32);
        fn glGenFramebuffers(n: i32, names: *mut u32);
        fn glDeleteFramebuffers(n: i32, names: *const u32);
        fn glBindFramebuffer(target: u32, name: u32);
        fn glFramebufferTexture2D(target: u32, attachment: u32, texture_target: u32, texture: u32, level: i32);
        fn glCheckFramebufferStatus(target: u32) -> u32;
        fn glCreateShader(kind: u32) -> u32;
        fn glShaderSource(shader: u32, n: i32, text: *const *const c_char, lengths: *const i32);
        fn glCompileShader(shader: u32);
        fn glDeleteShader(shader: u32);
        fn glCreateProgram() -> u32;
        fn glAttachShader(program: u32, shader: u32);
        fn glLinkProgram(program: u32);
        fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
        fn glGetProgramInfoLog(program: u32, size: i32, length: *mut i32, text: *mut c_char);
        fn glDeleteProgram(program: u32);
        fn glUseProgram(program: u32);
        fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
        fn glUniform4f(location: i32, x: f32, y: f32, z: f32, w: f32);
        fn glUniform1i(location: i32, value: i32);
        fn glGenVertexArrays(n: i32, names: *mut u32);
        fn glBindVertexArray(name: u32);
        fn glClearColor(r: f32, g: f32, b: f32, a: f32);
        fn glClear(what: u32);
        fn glViewport(x: i32, y: i32, w: i32, h: i32);
        fn glEnable(what: u32);
        fn glDisable(what: u32);
        fn glBlendFunc(source: u32, target: u32);
        fn glDrawArrays(mode: u32, first: i32, count: i32);
        fn glCopyTexSubImage2D(target: u32, level: i32, x: i32, y: i32, from_x: i32, from_y: i32, w: i32, h: i32);
        fn glReadPixels(x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, data: *mut c_void);
        fn glFlush();
        fn glGenBuffers(n: i32, names: *mut u32);
        fn glDeleteBuffers(n: i32, names: *const u32);
        fn glBindBuffer(target: u32, name: u32);
        fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
        fn glMapBufferRange(target: u32, offset: isize, size: isize, access: u32) -> *mut c_void;
        fn glUnmapBuffer(target: u32) -> u8;
        fn glFenceSync(condition: u32, flags: u32) -> Handle;
        fn glClientWaitSync(fence: Handle, flags: u32, nanoseconds: u64) -> u32;
        fn glDeleteSync(fence: Handle);
    }
}

pub(super) mod c {
    pub const TEXTURE_2D: u32 = 0x0DE1;
    pub const TEXTURE0: u32 = 0x84C0;
    pub const RGBA: u32 = 0x1908;
    pub const RGBA8: u32 = 0x8058;
    pub const UNSIGNED_BYTE: u32 = 0x1401;
    pub const FRAMEBUFFER: u32 = 0x8D40;
    pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
    pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
    pub const UNPACK_ROW_LENGTH: u32 = 0x0CF2;
    pub const TRIANGLES: u32 = 4;
    pub const VERTEX_SHADER: u32 = 0x8B31;
    pub const FRAGMENT_SHADER: u32 = 0x8B30;
    pub const PIXEL_PACK_BUFFER: u32 = 0x88EB;
    pub const STREAM_READ: u32 = 0x88E1;
    pub const MAP_READ: u32 = 1;
    pub const COMMANDS_COMPLETE: u32 = 0x9117;
    pub const FLUSH_COMMANDS: u32 = 1;
    pub const TIMEOUT_EXPIRED: u32 = 0x911B;
    pub const WAIT_FAILED: u32 = 0x911D;
    pub const LINK_STATUS: u32 = 0x8B82;
}

/// Four letters of a DRM pixel format.
pub const fn fourcc(name: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*name)
}
/// "The driver knows the layout": what a buffer without a stated modifier has.
pub const MODIFIER_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

const SWIZZLE_R: u32 = 0x8E42;
const SWIZZLE_B: u32 = 0x8E44;

type CreateImage = unsafe extern "C" fn(Handle, Handle, u32, Handle, *const i32) -> Handle;
type DestroyImage = unsafe extern "C" fn(Handle, Handle) -> u32;
type ImageToTexture = unsafe extern "C" fn(u32, Handle);
type QueryModifiers = unsafe extern "C" fn(Handle, i32, i32, *mut u64, *mut u32, *mut i32) -> u32;

/// The card; cheap to clone.
#[derive(Clone)]
pub struct Device(Arc<Card>);
impl Deref for Device {
    type Target = Card;
    fn deref(&self) -> &Card {
        &self.0
    }
}
pub struct Card {
    egl: &'static Egl,
    pub(super) gl: &'static Gl,
    display: Handle,
    buffers: Handle,
    context: Handle,
    create_image: CreateImage,
    destroy_image: DestroyImage,
    image_to_texture: ImageToTexture,
    query_modifiers: Option<QueryModifiers>,
    turn: Mutex<()>,
    pub adapter_name: String,
    /// PCI vendor id: picks a hardware encoder of the same card. 0 = unknown.
    pub vendor_id: u32,
    /// `/dev/dri/renderD128`: VAAPI opens the same card by it.
    pub render_node: PathBuf,
    /// The card that encodes, when it is another one than this, which captures.
    coder: OnceLock<Device>,
}
// SAFETY: the context is current only in the thread that holds `turn` (see `enter`); the rest is read-only.
unsafe impl Send for Card {}
unsafe impl Sync for Card {}

thread_local! {
    /// The cards this thread has entered, the current one last.
    static ENTERED: RefCell<Vec<*const Card>> = const { RefCell::new(Vec::new()) };
}
/// While it lives, this thread may use the card. Can be asked for again by the thread that has it, and for a second
/// card within the first: afterwards the first one is current again.
pub struct Current<'a> {
    card: &'a Card,
    switched: bool,
    turn: Option<MutexGuard<'a, ()>>,
    _this_thread: PhantomData<*const ()>,
}
impl Drop for Current<'_> {
    fn drop(&mut self) {
        let before = ENTERED.with_borrow_mut(|e| {
            e.pop();
            e.last().copied()
        });
        if self.switched {
            let none = std::ptr::null_mut();
            // SAFETY: the card before this one is still entered by a `Current` that outlives this one, with its turn;
            // this card's own turn is given back after its context was let go.
            unsafe {
                match before.map(|b| &*b) {
                    Some(b) => (b.egl.eglMakeCurrent)(b.display, none, none, b.context),
                    None => (self.card.egl.eglMakeCurrent)(self.card.display, none, none, none),
                };
            }
        }
        debug_assert!(self.switched || self.turn.is_none());
    }
}

/// The render nodes of this PC, in the order in which the settings number the cards (`lag-core`: by `cardN`).
pub(crate) fn render_nodes() -> Vec<PathBuf> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD")))
        .collect();
    nodes.sort_by_key(|n| (sysfs(n, "vendor").is_none(), card_number(n), n.clone()));
    nodes
}
/// `N` of the `/sys/class/drm/cardN` that is the same card.
fn card_number(node: &std::path::Path) -> Option<u32> {
    let cards = std::fs::read_dir(sysfs_dir(node)?.join("drm")).ok()?;
    let number = |e: std::fs::DirEntry| e.file_name().to_str()?.strip_prefix("card")?.parse().ok();
    cards.flatten().find_map(number)
}
/// How many monitors are plugged into the card.
fn monitors_on(node: &std::path::Path) -> usize {
    let Some(card) = card_number(node).and_then(|n| Some(sysfs_dir(node)?.join(format!("drm/card{n}")))) else {
        return 0;
    };
    let outputs = std::fs::read_dir(card).into_iter().flatten().flatten();
    outputs.filter(|o| std::fs::read_to_string(o.path().join("status")).is_ok_and(|s| s.trim() == "connected")).count()
}
fn sysfs_dir(node: &std::path::Path) -> Option<PathBuf> {
    Some(PathBuf::from("/sys/class/drm").join(node.file_name()?).join("device"))
}
/// What the kernel says of a card: `boot_vga` is the one the PC starts on.
fn sysfs(node: &std::path::Path, what: &str) -> Option<String> {
    Some(std::fs::read_to_string(sysfs_dir(node)?.join(what)).ok()?.trim().to_owned())
}
fn vendor_by_name(name: &str) -> u32 {
    let has = |part: &str| name.to_ascii_lowercase().contains(part);
    match () {
        _ if has("nvidia") || has("geforce") => VENDOR_NVIDIA,
        _ if has("amd") || has("radeon") => VENDOR_AMD,
        _ if has("intel") => VENDOR_INTEL,
        _ => 0,
    }
}

impl Device {
    /// The card that encodes what this one captures: mostly itself.
    pub fn coder(&self) -> &Self {
        self.0.coder.get().unwrap_or(self)
    }
    /// Another card encodes.
    pub fn with_coder(self, coder: Device) -> Self {
        let _ = self.0.coder.set(coder);
        self
    }
    /// The card the screens hang on captures: the desktop's pictures are there already. The chosen card (-1: that same
    /// one) encodes.
    pub fn for_screen(adapter_index: i32) -> Result<Self, String> {
        let nodes = render_nodes();
        let screen = nodes.iter().max_by_key(|n| (monitors_on(n), sysfs(n, "boot_vga").as_deref() == Some("1")));
        let chosen = usize::try_from(adapter_index).ok().and_then(|i| nodes.get(i));
        match (screen, chosen) {
            (Some(screen), Some(chosen)) if screen != chosen => match Self::open(screen.clone()) {
                Ok(device) => Ok(device.with_coder(Self::open(chosen.clone())?)),
                Err(e) => {
                    log::info!("[gl] {}: {e}", screen.display());
                    Self::open(chosen.clone())
                }
            },
            (Some(screen), _) => Self::open(screen.clone()).or_else(|_| Self::new(adapter_index)),
            _ => Self::new(adapter_index),
        }
    }
    /// `adapter_index`: which card (the user's choice); -1 = the one the PC starts on.
    pub fn new(adapter_index: i32) -> Result<Self, String> {
        let nodes = render_nodes();
        let main = || nodes.iter().find(|n| sysfs(n, "boot_vga").as_deref() == Some("1")).or(nodes.first());
        let node = usize::try_from(adapter_index).ok().and_then(|i| nodes.get(i)).or_else(main);
        let node = node.ok_or("this PC has no graphics card that Lag can use (/dev/dri/renderD*)")?;
        Self::open(node.clone())
    }
    fn open(render_node: PathBuf) -> Result<Self, String> {
        let (egl, gl) = (Egl::get()?, Gl::get()?);
        let (display, buffers) = display_of(egl, &render_node)?;
        // SAFETY: plain EGL set-up; the context is given back by `Card::drop` or the error paths below.
        unsafe {
            const OPENGL_ES_API: u32 = 0x30A0;
            const EXTENSIONS: i32 = 0x3055;
            const CONTEXT_MAJOR: i32 = 0x3098;
            const NONE: i32 = 0x3038;
            (egl.eglBindAPI)(OPENGL_ES_API);
            let null = std::ptr::null_mut();
            let context = (egl.eglCreateContext)(display, null, null, [CONTEXT_MAJOR, 3, NONE].as_ptr());
            if context.is_null() || (egl.eglMakeCurrent)(display, null, null, context) == 0 {
                return Err(format!("OpenGL ES 3 failed (EGL 0x{:X})", (egl.eglGetError)()));
            }
            let extensions = text((egl.eglQueryString)(display, EXTENSIONS));
            let find = |name: &CStr| (egl.eglGetProcAddress)(name.as_ptr());
            let all = (
                find(c"eglCreateImageKHR"),
                find(c"eglDestroyImageKHR"),
                find(c"glEGLImageTargetTexture2DOES"),
                extensions.contains("EGL_EXT_image_dma_buf_import"),
            );
            let (Some(create), Some(destroy), Some(target), true) = all else {
                (egl.eglMakeCurrent)(display, null, null, null);
                (egl.eglDestroyContext)(display, context);
                return Err("the graphics driver cannot share pictures (EGL_EXT_image_dma_buf_import)".into());
            };
            let modifiers = extensions.contains("EGL_EXT_image_dma_buf_import_modifiers");
            const RENDERER: u32 = 0x1F01;
            let adapter_name = text((gl.glGetString)(RENDERER).cast());
            let vendor = sysfs(&render_node, "vendor");
            let vendor = vendor.and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
            // no attributes are ever used, but OpenGL ES 3 wants a vertex array for drawing
            let mut array = 0;
            (gl.glGenVertexArrays)(1, &mut array);
            (gl.glBindVertexArray)(array);
            (egl.eglMakeCurrent)(display, null, null, null);
            log::info!("[gl] {adapter_name} on {}.", render_node.display());
            Ok(Self(Arc::new(Card {
                egl,
                gl,
                display,
                buffers,
                context,
                create_image: std::mem::transmute::<Proc, CreateImage>(create),
                destroy_image: std::mem::transmute::<Proc, DestroyImage>(destroy),
                image_to_texture: std::mem::transmute::<Proc, ImageToTexture>(target),
                query_modifiers: find(c"eglQueryDmaBufModifiersEXT")
                    .filter(|_| modifiers)
                    .map(|f| std::mem::transmute::<Proc, QueryModifiers>(f)),
                turn: Mutex::new(()),
                vendor_id: vendor.unwrap_or_else(|| vendor_by_name(&adapter_name)),
                adapter_name,
                render_node,
                coder: OnceLock::new(),
            })))
        }
    }
}
/// The EGL display and the buffer manager of a card. They stay open while Lag runs: closing the last one unloads the driver, and a thread
/// that used it crashes when it ends (Mesa leaves its clean-up registered with the thread).
fn display_of(egl: &Egl, node: &std::path::Path) -> Result<(Handle, Handle), String> {
    static OPEN: Mutex<Vec<(PathBuf, [usize; 2], File)>> = Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, [display, buffers], _)) = open.iter().find(|(n, ..)| n == node) {
        return Ok((*display as Handle, *buffers as Handle));
    }
    let gbm = Gbm::get()?;
    let file = File::options().read(true).write(true).open(node).map_err(|e| format!("{}: {e}", node.display()))?;
    const PLATFORM_GBM: u32 = 0x31D7;
    // SAFETY: the descriptor stays open with the display.
    let (display, buffers) = unsafe {
        let device = (gbm.gbm_create_device)(file.as_raw_fd());
        if device.is_null() {
            return Err(format!("{} has no buffer manager", node.display()));
        }
        let display = (egl.eglGetPlatformDisplay)(PLATFORM_GBM, device, std::ptr::null());
        if display.is_null() || (egl.eglInitialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
            return Err(format!("{} does not open (EGL 0x{:X})", node.display(), (egl.eglGetError)()));
        }
        (display, device)
    };
    open.push((node.to_owned(), [display as usize, buffers as usize], file));
    Ok((display, buffers))
}
/// A C string of the driver's.
unsafe fn text(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        CStr::from_ptr(s).to_string_lossy().into_owned()
    }
}
impl Card {
    pub fn enter(&self) -> Current<'_> {
        let this: *const Card = self;
        let (current, held) = ENTERED.with_borrow(|e| (e.last() == Some(&this), e.contains(&this)));
        let turn = (!held).then(|| self.turn.lock().unwrap_or_else(|e| e.into_inner()));
        ENTERED.with_borrow_mut(|e| e.push(this));
        if !current {
            let none = std::ptr::null_mut();
            // SAFETY: nobody else has the context: this thread holds the turn.
            unsafe { (self.egl.eglMakeCurrent)(self.display, none, none, self.context) };
        }
        Current { card: self, switched: !current, turn, _this_thread: PhantomData }
    }
    /// The layouts in which the card can read pictures of `format` as an ordinary texture. Empty = the driver does
    /// not say, then the sender's choice is taken without naming it.
    pub fn modifiers(&self, format: u32) -> Vec<u64> {
        let Some(query) = self.query_modifiers else { return Vec::new() };
        let (mut list, mut external, mut n) = ([0u64; 128], [0u32; 128], 0);
        // SAFETY: both arrays have the stated size.
        unsafe { query(self.display, format as i32, 128, list.as_mut_ptr(), external.as_mut_ptr(), &mut n) };
        (0..n.clamp(0, 128) as usize).filter(|&i| external[i] == 0).map(|i| list[i]).collect()
    }
}
impl Card {
    /// Of how many parts a picture in this layout consists: compressed ones carry a part or two with notes.
    pub fn parts(&self, format: u32, modifier: u64) -> usize {
        let Ok(gbm) = Gbm::get() else { return 1 };
        // SAFETY: the buffer manager stays open while Lag runs.
        let n = unsafe { (gbm.gbm_device_get_format_modifier_plane_count)(self.buffers, format, modifier) };
        n.max(1) as usize
    }
    /// Those of its layouts that need more than `most` parts.
    pub fn layouts_over(&self, format: u32, most: usize) -> Vec<u64> {
        self.modifiers(format).into_iter().filter(|m| self.parts(format, *m) > most).collect()
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: the last owner; every texture and program holds a `Device`, so none is left.
        unsafe { (self.egl.eglDestroyContext)(self.display, self.context) };
    }
}

/// One plane of a shared picture. The descriptor stays the caller's.
#[derive(Debug, Clone, Copy)]
pub struct Plane {
    pub fd: RawFd,
    pub offset: u32,
    pub pitch: u32,
}
/// A picture on the card: a captured frame, or what an encoder reads.
pub struct Texture {
    device: Device,
    pub(super) name: u32,
    image: Handle,
    pub width: u32,
    pub height: u32,
    /// The part that is shown: left, top, width, height. A recorded window can be smaller than its picture.
    pub(super) part: [u32; 4],
}
// SAFETY: only names of things in the context, which is entered before each use.
unsafe impl Send for Texture {}
unsafe impl Sync for Texture {}
pub type Frame = Texture;

impl Texture {
    pub(super) fn device(&self) -> &Device {
        &self.device
    }
    fn named(device: &Device, width: u32, height: u32) -> Self {
        let mut name = 0;
        let gl = device.gl;
        const MIN_FILTER: u32 = 0x2801;
        const MAG_FILTER: u32 = 0x2800;
        const WRAP_S: u32 = 0x2802;
        const WRAP_T: u32 = 0x2803;
        const LINEAR: i32 = 0x2601;
        const CLAMP: i32 = 0x812F;
        // SAFETY: called with the context entered.
        unsafe {
            (gl.glGenTextures)(1, &mut name);
            (gl.glBindTexture)(c::TEXTURE_2D, name);
            for (what, value) in [(MIN_FILTER, LINEAR), (MAG_FILTER, LINEAR), (WRAP_S, CLAMP), (WRAP_T, CLAMP)] {
                (gl.glTexParameteri)(c::TEXTURE_2D, what, value);
            }
        }
        Self { device: device.clone(), name, image: std::ptr::null_mut(), width, height, part: [0, 0, width, height] }
    }
    /// An empty picture, four bytes per pixel.
    pub fn new(device: &Device, width: u32, height: u32) -> Result<Self, String> {
        let _current = device.enter();
        let it = Self::named(device, width, height);
        // SAFETY: the texture is bound.
        unsafe { (device.gl.glTexStorage2D)(c::TEXTURE_2D, 1, c::RGBA8, width as i32, height as i32) };
        check(device, "a picture on the card")?;
        Ok(it)
    }
    /// Another program's (or the encoder's) picture, without copying it.
    pub fn import(
        device: &Device,
        (width, height): (u32, u32),
        format: u32,
        modifier: u64,
        planes: &[Plane],
    ) -> Result<Self, String> {
        // EGL_DMA_BUF_PLANEn: descriptor, offset, pitch, modifier low, modifier high
        const PLANES: [[i32; 5]; 4] = [
            [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
            [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
            [0x3278, 0x3279, 0x327A, 0x3447, 0x3448],
            [0x3440, 0x3441, 0x3442, 0x3449, 0x344A],
        ];
        const WIDTH: i32 = 0x3057;
        const HEIGHT: i32 = 0x3056;
        const FORMAT: i32 = 0x3271;
        const LINUX_DMA_BUF: u32 = 0x3270;
        const NONE: i32 = 0x3038;
        let mut list = vec![WIDTH, width as i32, HEIGHT, height as i32, FORMAT, format as i32];
        for (names, plane) in PLANES.iter().zip(planes) {
            list.extend([names[0], plane.fd, names[1], plane.offset as i32, names[2], plane.pitch as i32]);
            if modifier != MODIFIER_INVALID && device.query_modifiers.is_some() {
                list.extend([names[3], modifier as u32 as i32, names[4], (modifier >> 32) as u32 as i32]);
            }
        }
        list.push(NONE);
        let _current = device.enter();
        let null = std::ptr::null_mut();
        // SAFETY: a terminated attribute list; the image is owned by the texture below.
        let image = unsafe { (device.create_image)(device.display, null, LINUX_DMA_BUF, null, list.as_ptr()) };
        if image.is_null() {
            let error = unsafe { (device.egl.eglGetError)() };
            let layout: Vec<_> = planes.iter().map(|p| format!("{}+{}", p.pitch, p.offset)).collect();
            let name = String::from_utf8_lossy(&format.to_le_bytes()).into_owned();
            return Err(format!(
                "the card does not take this picture ({width}x{height} {name}, modifier 0x{modifier:X}, planes {}, EGL 0x{error:X})",
                layout.join(" ")
            ));
        }
        let mut it = Self::named(device, width, height);
        it.image = image;
        // SAFETY: the new texture is bound, the image is alive.
        unsafe { (device.image_to_texture)(c::TEXTURE_2D, image) };
        check(device, "sharing a picture")?;
        Ok(it)
    }
    /// Only this part of the picture counts; None or nonsense = all of it.
    pub fn show(&mut self, part: Option<[i32; 4]>) {
        let whole = [0, 0, self.width, self.height];
        let inside = |p: [i32; 4]| {
            let [x, y, w, h] = p.map(|v| u32::try_from(v).ok());
            let (x, y, w, h) = (x?, y?, w?, h?);
            let fits = w > 1 && h > 1 && x.checked_add(w)? <= self.width && y.checked_add(h)? <= self.height;
            fits.then_some([x, y, w, h])
        };
        self.part = part.and_then(inside).unwrap_or(whole);
    }
    /// Width and height of the shown part.
    pub fn shown(&self) -> (u32, u32) {
        (self.part[2], self.part[3])
    }
    pub(crate) fn shown_part(&self) -> [u32; 4] {
        self.part
    }
    /// The shown part as a picture of its own.
    pub fn copy(&self) -> Result<Self, String> {
        let _current = self.device.enter();
        let [x, y, w, h] = self.part;
        let copy = Self::new(&self.device, w, h)?;
        let gl = self.device.gl;
        let mut buffer = 0;
        // SAFETY: both textures live; the framebuffer is gone again at the end.
        unsafe {
            (gl.glGenFramebuffers)(1, &mut buffer);
            (gl.glBindFramebuffer)(c::FRAMEBUFFER, buffer);
            (gl.glFramebufferTexture2D)(c::FRAMEBUFFER, c::COLOR_ATTACHMENT0, c::TEXTURE_2D, self.name, 0);
            (gl.glBindTexture)(c::TEXTURE_2D, copy.name);
            (gl.glCopyTexSubImage2D)(c::TEXTURE_2D, 0, 0, 0, x as i32, y as i32, w as i32, h as i32);
            (gl.glDeleteFramebuffers)(1, &buffer);
            // the copy has the bytes as they are, so they are read the same way
            for what in [SWIZZLE_R, SWIZZLE_B] {
                let mut value = 0;
                (gl.glBindTexture)(c::TEXTURE_2D, self.name);
                (gl.glGetTexParameteriv)(c::TEXTURE_2D, what, &mut value);
                (gl.glBindTexture)(c::TEXTURE_2D, copy.name);
                (gl.glTexParameteri)(c::TEXTURE_2D, what, value);
            }
        }
        check(&self.device, "copying a frame")?;
        Ok(copy)
    }
    /// Whether blue comes first in the picture's bytes.
    pub(crate) fn is_bgr(&self) -> bool {
        const BLUE: i32 = 0x1905;
        let _current = self.device.enter();
        let mut value = 0;
        // SAFETY: the texture lives.
        unsafe {
            (self.device.gl.glBindTexture)(c::TEXTURE_2D, self.name);
            (self.device.gl.glGetTexParameteriv)(c::TEXTURE_2D, SWIZZLE_R, &mut value);
        }
        value == BLUE
    }
    /// Fills the picture from memory; `bgr`: blue comes first, as screens have it.
    pub fn upload(&self, pixels: &[u8], pitch: usize, bgr: bool) -> Result<(), String> {
        let row = self.width as usize * 4;
        if pitch < row
            || !pitch.is_multiple_of(4)
            || pixels.len() < pitch * (self.height as usize).saturating_sub(1) + row
        {
            return Err("a frame smaller than it says".into());
        }
        const RED: i32 = 0x1903;
        const BLUE: i32 = 0x1905;
        let _current = self.device.enter();
        let gl = self.device.gl;
        // SAFETY: the size of `pixels` was checked above.
        unsafe {
            (gl.glBindTexture)(c::TEXTURE_2D, self.name);
            (gl.glTexParameteri)(c::TEXTURE_2D, SWIZZLE_R, if bgr { BLUE } else { RED });
            (gl.glTexParameteri)(c::TEXTURE_2D, SWIZZLE_B, if bgr { RED } else { BLUE });
            (gl.glPixelStorei)(c::UNPACK_ROW_LENGTH, (pitch / 4) as i32);
            (gl.glTexSubImage2D)(
                c::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                c::RGBA,
                c::UNSIGNED_BYTE,
                pixels.as_ptr().cast(),
            );
            (gl.glPixelStorei)(c::UNPACK_ROW_LENGTH, 0);
        }
        check(&self.device, "taking a frame from memory")
    }
}
impl Drop for Texture {
    fn drop(&mut self) {
        let _current = self.device.enter();
        // SAFETY: both are this texture's own.
        unsafe {
            (self.device.gl.glDeleteTextures)(1, &self.name);
            if !self.image.is_null() {
                (self.device.destroy_image)(self.device.display, self.image);
            }
        }
    }
}
/// The error the last calls left behind, if any.
pub(crate) fn check(device: &Device, what: &str) -> Result<(), String> {
    // SAFETY: called with the context entered.
    match unsafe { (device.gl.glGetError)() } {
        0 => Ok(()),
        e => Err(format!("{what} failed (OpenGL 0x{e:X})")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::fd::FromRawFd;

    /// The card of this PC, or None where there is none (a build server).
    pub fn card() -> Option<Device> {
        let _ = std::fs::read_dir("/dev/dri").ok()?;
        Device::new(-1).map_err(|e| eprintln!("skipped: {e}")).ok()
    }
    lag_ffi::library! {
        struct Buffers = c"libgbm.so.1" {
            fn gbm_create_device(fd: c_int) -> Handle;
            fn gbm_bo_create(device: Handle, w: u32, h: u32, format: u32, flags: u32) -> Handle;
            fn gbm_bo_get_fd(buffer: Handle) -> c_int;
            fn gbm_bo_get_stride(buffer: Handle) -> u32;
            fn gbm_bo_get_modifier(buffer: Handle) -> u64;
        }
    }
    /// A picture of the kind the ScreenCast portal hands over: made outside of OpenGL, known by its descriptor.
    pub fn shared(d: &Device, w: u32, h: u32, format: u32) -> Option<(u64, Plane, File)> {
        const RENDERING: u32 = 4;
        let node = File::options().read(true).write(true).open(&d.render_node).ok()?;
        let gbm = Buffers::get().ok()?;
        unsafe {
            let device = (gbm.gbm_create_device)(node.as_raw_fd());
            std::mem::forget(node); // the device uses it until the end of the test
            let buffer = (gbm.gbm_bo_create)(device, w, h, format, RENDERING);
            if buffer.is_null() {
                return None;
            }
            let fd = (gbm.gbm_bo_get_fd)(buffer);
            let plane = Plane { fd, offset: 0, pitch: (gbm.gbm_bo_get_stride)(buffer) };
            (fd >= 0).then(|| ((gbm.gbm_bo_get_modifier)(buffer), plane, File::from_raw_fd(fd)))
        }
    }

    #[test]
    fn the_vendor_is_known_from_the_name_too() {
        assert_eq!(vendor_by_name("D3D12 (AMD Radeon(TM) Graphics)"), VENDOR_AMD);
        assert_eq!(vendor_by_name("NVIDIA GeForce RTX 4070/PCIe/SSE2"), VENDOR_NVIDIA);
        assert_eq!(vendor_by_name("Mesa Intel(R) UHD Graphics 630 (CFL GT2)"), VENDOR_INTEL);
        assert_eq!(vendor_by_name("llvmpipe (LLVM 23.1.5, 256 bits)"), 0);
        assert_eq!(fourcc(b"XR24"), 0x3432_5258);
    }
    #[test]
    fn the_card_changes_hands_between_threads() {
        let Some(card) = card() else { return };
        let _t = Texture::new(&card, 64, 64).unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..20 {
                        let _outer = card.enter();
                        let _inner = card.enter();
                        let t = Texture::new(&card, 32, 16).unwrap();
                        t.upload(&[7; 32 * 16 * 4], 128, true).unwrap();
                        assert!(t.upload(&[7; 100], 128, true).is_err());
                    }
                });
            }
        });
        assert!(ENTERED.with_borrow(Vec::is_empty));
    }
    #[test]
    fn two_cards_do_not_mix_in_one_thread() {
        let (Some(one), Some(two)) = (card(), card()) else { return };
        let _outer = one.enter();
        let a = Texture::new(&one, 8, 8).unwrap();
        {
            let b = Texture::new(&two, 16, 16).unwrap();
            b.upload(&[9; 16 * 16 * 4], 64, true).unwrap();
            let _again = one.enter();
            a.upload(&[7; 8 * 8 * 4], 32, false).unwrap();
            assert!(b.is_bgr() && !a.is_bgr());
        }
        a.copy().unwrap();
    }
}
