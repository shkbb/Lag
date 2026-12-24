//! The screen from the X server itself, where the desktop has no portal for it (Xfce, i3, Openbox). X lets every
//! program read the screen, so nothing is asked. Frames come in memory, and only when something changed.
use super::gl::{Device, Texture};
use lag_core::hardware::MonitorInfo;
use std::{
    os::fd::AsRawFd,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        damage::{self, ConnectionExt as _},
        randr::ConnectionExt as _,
        shm::ConnectionExt as _,
        xfixes::{self, ConnectionExt as _, GetCursorImageReply},
        xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat, Window},
        Event,
    },
    rust_connection::RustConnection,
};

type Failure = Box<dyn std::error::Error>;

/// The session itself is X11: under Wayland the X server sees only the programs that use it.
pub fn is_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some()
}

/// Memory that the X server writes the picture into.
struct Shared {
    segment: u32,
    memory: NonNull<u8>,
    length: usize,
}
// SAFETY: plain memory that only its owner uses.
unsafe impl Send for Shared {}
impl Shared {
    fn new(x: &RustConnection, length: usize) -> Result<Self, Failure> {
        let segment = x.generate_id()?;
        let file = x.shm_create_segment(segment, length as u32, false)?.reply()?.shm_fd;
        // SAFETY: a new mapping of a file of this length; the result is checked.
        let memory = unsafe {
            let access = libc::PROT_READ | libc::PROT_WRITE;
            libc::mmap(std::ptr::null_mut(), length, access, libc::MAP_SHARED, file.as_raw_fd(), 0)
        };
        let memory = (memory != libc::MAP_FAILED).then(|| NonNull::new(memory.cast())).flatten();
        Ok(Self { segment, memory: memory.ok_or("no shared memory")?, length })
    }
    /// The server writes only between a question and its answer.
    fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: mapped with this length and borrowed as long as `self`.
        unsafe { std::slice::from_raw_parts_mut(self.memory.as_ptr(), self.length) }
    }
}
impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: mapped in `new` with this length.
        unsafe { libc::munmap(self.memory.as_ptr().cast(), self.length) };
    }
}

struct Reader {
    x: RustConnection,
    root: Window,
    /// Left, top, width, height of the main screen.
    part: (i16, i16, u16, u16),
    shared: Shared,
    changes: damage::Damage,
    /// The places that changed, NONE where the whole X screen is one monitor.
    changed_parts: xfixes::Region,
    cursor: bool,
}
/// The monitors of the X screen.
pub fn monitors() -> Result<Vec<MonitorInfo>, Failure> {
    let (x, number) = x11rb::connect(None)?;
    let root = x.setup().roots.get(number).ok_or("no screen")?.root;
    let known = x.randr_get_screen_resources_current(root)?.reply()?;
    let rate = |output: u32| -> Option<u32> {
        let crtc = x.randr_get_output_info(output, 0).ok()?.reply().ok()?.crtc;
        let mode = x.randr_get_crtc_info(crtc, 0).ok()?.reply().ok()?.mode;
        let mode = known.modes.iter().find(|m| m.id == mode)?;
        let dots = u32::from(mode.htotal) * u32::from(mode.vtotal);
        (dots > 0).then(|| (f64::from(mode.dot_clock) / f64::from(dots)).round() as u32)
    };
    let mut found = Vec::new();
    for m in x.randr_get_monitors(root, true)?.reply()?.monitors {
        let name = x.get_atom_name(m.name)?.reply()?.name;
        found.push(MonitorInfo {
            device_name: String::from_utf8_lossy(&name).into_owned(),
            x: m.x.into(),
            y: m.y.into(),
            width: m.width.into(),
            height: m.height.into(),
            is_primary: m.primary,
            refresh_rate: m.outputs.first().and_then(|o| rate(*o)).unwrap_or(0),
            ..Default::default()
        });
    }
    Ok(found)
}
impl Reader {
    /// `part`: the monitor, None = the main one.
    fn new(cursor: bool, part: Option<(i16, i16, u16, u16)>) -> Result<Self, Failure> {
        let (x, number) = x11rb::connect(None)?;
        let screen = x.setup().roots.get(number).ok_or("no screen")?;
        let (root, depth) = (screen.root, screen.root_depth);
        let whole = (0, 0, screen.width_in_pixels, screen.height_in_pixels);
        let bits = x.setup().pixmap_formats.iter().find(|f| f.depth == depth).map(|f| f.bits_per_pixel);
        if depth != 24 || bits != Some(32) {
            return Err(format!("a screen of {depth} bits").into());
        }
        let monitors = x.randr_get_monitors(root, true).ok().and_then(|c| c.reply().ok());
        let main = monitors.and_then(|m| m.monitors.iter().find(|m| m.primary).or(m.monitors.first()).cloned());
        let part = part.or(main.map(|m| (m.x, m.y, m.width, m.height))).unwrap_or(whole);
        x.shm_query_version()?.reply()?;
        x.xfixes_query_version(5, 0)?.reply()?;
        x.damage_query_version(1, 1)?.reply()?;
        let shared = Shared::new(&x, usize::from(part.2) * usize::from(part.3) * 4)?;
        let changes = x.generate_id()?;
        x.damage_create(changes, root, damage::ReportLevel::NON_EMPTY)?.check()?;
        let changed_parts = if part == whole { x11rb::NONE } else { x.generate_id()? };
        if changed_parts != x11rb::NONE {
            x.xfixes_create_region(changed_parts, &[])?.check()?;
        }
        // another resolution
        let hear = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        x.change_window_attributes(root, &hear)?.check()?;
        Ok(Self { x, root, part, shared, changes, changed_parts, cursor })
    }
    /// Whether the picture changed since the last call.
    fn changed(&self, pointer: &mut (i16, i16)) -> Result<bool, Failure> {
        let mut changed = false;
        while let Some(event) = self.x.poll_for_event()? {
            match event {
                Event::DamageNotify(_) => changed = true,
                Event::ConfigureNotify(e) if e.window == self.root => return Err("the screen has another size".into()),
                Event::Error(e) => return Err(format!("{e:?}").into()),
                _ => {}
            }
        }
        if changed {
            // before the picture is read: what changes after that is told again
            self.x.damage_subtract(self.changes, x11rb::NONE, self.changed_parts)?;
            if self.changed_parts != x11rb::NONE {
                // a video on another monitor is no reason to read this one
                let places = self.x.xfixes_fetch_region(self.changed_parts)?.reply()?.rectangles;
                changed = places.iter().any(|r| overlap((r.x, r.y, r.width, r.height), self.part));
            }
        }
        if self.cursor {
            let at = self.x.query_pointer(self.root)?.reply()?;
            let now = (at.root_x, at.root_y);
            let before = std::mem::replace(pointer, now);
            // as far as the largest pointers go
            let near = |(x, y): (i16, i16)| overlap((x.saturating_sub(128), y.saturating_sub(128), 256, 256), self.part);
            changed |= before != now && (near(before) || near(now));
        }
        Ok(changed)
    }
    fn read(&mut self) -> Result<(), Failure> {
        let (left, top, width, height) = self.part;
        let (all, kind) = (u32::MAX, ImageFormat::Z_PIXMAP.into());
        self.x.shm_get_image(self.root, left, top, width, height, all, kind, self.shared.segment, 0)?.reply()?;
        if self.cursor {
            let cursor = self.x.xfixes_get_cursor_image()?.reply()?;
            draw(self.shared.pixels(), (width.into(), height.into()), (left, top), &cursor);
        }
        Ok(())
    }
}
fn overlap(a: (i16, i16, u16, u16), b: (i16, i16, u16, u16)) -> bool {
    let meet = |a: i16, al: u16, b: i16, bl: u16| {
        i32::from(a) < i32::from(b) + i32::from(bl) && i32::from(b) < i32::from(a) + i32::from(al)
    };
    meet(a.0, a.2, b.0, b.2) && meet(a.1, a.3, b.1, b.3)
}
/// The mouse pointer is not a part of the picture that X gives.
fn draw(pixels: &mut [u8], (width, height): (i32, i32), (left, top): (i16, i16), cursor: &GetCursorImageReply) {
    let x = i32::from(cursor.x) - i32::from(cursor.xhot) - i32::from(left);
    let y = i32::from(cursor.y) - i32::from(cursor.yhot) - i32::from(top);
    for (row, line) in (y..).zip(cursor.cursor_image.chunks(usize::from(cursor.width).max(1))) {
        for (column, argb) in (x..).zip(line) {
            let [blue, green, red, alpha] = argb.to_le_bytes();
            if alpha == 0 || !(0..width).contains(&column) || !(0..height).contains(&row) {
                continue;
            }
            let at = (row * width + column) as usize * 4;
            // the colours are multiplied by the alpha already
            for (below, above) in pixels[at..at + 3].iter_mut().zip([blue, green, red]) {
                *below = above.saturating_add((u32::from(*below) * u32::from(255 - alpha) / 255) as u8);
            }
        }
    }
}

/// One picture of the main screen without the pointer: width, height, RGBA.
pub fn picture() -> Result<(u32, u32, Vec<u8>), String> {
    let take = || -> Result<_, Failure> {
        let mut reader = Reader::new(false, None)?;
        reader.read()?;
        let mut pixels = reader.shared.pixels().to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            *pixel = [pixel[2], pixel[1], pixel[0], 255];
        }
        Ok((reader.part.2.into(), reader.part.3.into(), pixels))
    };
    take().map_err(|e| format!("the X server: {e}"))
}

/// The screen as frames, from its own thread, until it is dropped.
pub struct Stream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Stream {
    pub fn open(
        device: &Device,
        cursor: bool,
        part: Option<(i16, i16, u16, u16)>,
        max_fps: i32,
        mut on_frame: super::stream::FrameSink,
        on_closed: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let mut reader = Reader::new(cursor, part).map_err(|e| format!("the X server: {e}"))?;
        let (_, _, width, height) = reader.part;
        let texture = Texture::new(device, width.into(), height.into())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let turn = Duration::from_secs(1) / max_fps.clamp(1, 1000) as u32;
        let run = move || {
            let mut pointer = (i16::MIN, 0);
            let mut first = true;
            let mut next = Instant::now();
            let mut frame = || -> Result<(), Failure> {
                if reader.changed(&mut pointer)? || std::mem::take(&mut first) {
                    reader.read()?;
                    texture.upload(reader.shared.pixels(), usize::from(width) * 4, true)?;
                    on_frame(&texture);
                }
                Ok(())
            };
            while !stopped.load(Ordering::Acquire) {
                if let Err(e) = frame() {
                    log::info!("[X11] the screen ended: {e}");
                    return on_closed();
                }
                next = (next + turn).max(Instant::now());
                std::thread::sleep(next.saturating_duration_since(Instant::now()).max(Duration::from_micros(200)));
            }
        };
        let thread = std::thread::Builder::new().name("LagX11Screen".into()).spawn(run).map_err(|e| e.to_string())?;
        Ok(Self { stop, thread: Some(thread) })
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_drawn_inside_the_picture_only() {
        let cursor = GetCursorImageReply {
            x: 101,
            y: 50,
            width: 2,
            height: 2,
            xhot: 1,
            yhot: 1,
            // opaque red, half black, nothing, opaque white
            cursor_image: vec![0xffff_0000, 0x8000_0000, 0, 0xffff_ffff],
            ..Default::default()
        };
        let mut pixels = vec![100u8; 3 * 2 * 4];
        draw(&mut pixels, (3, 2), (100, 49), &cursor);
        let at = |x: usize, y: usize| &pixels[(y * 3 + x) * 4..][..3];
        assert_eq!((at(0, 0), at(1, 0)), (&[0, 0, 255][..], &[49, 49, 49][..]));
        assert_eq!((at(0, 1), at(1, 1)), (&[100, 100, 100][..], &[255, 255, 255][..]));
        // over the edge
        draw(&mut pixels, (3, 2), (101, 50), &cursor);
        draw(&mut pixels, (3, 2), (99, 48), &cursor);
        assert_eq!(pixels.len(), 24);
    }
}
