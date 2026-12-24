//! Colour conversion and scaling on the card, BGRA to NV12 (BT.709, limited range): the counterpart of `convert.rs`
//! (D3D11's video processor), here as two small shaders with the same result.
use super::gl::{c, check, Device, Frame, Texture};
use super::readback::Readback;
use std::{ffi::CString, sync::Arc};

/// Where a frame of another shape lands in the output: centred, with black bars.
pub fn fit(in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> [f32; 4] {
    let full = [0., 0., out_w as f32, out_h as f32];
    if in_w == 0 || in_h == 0 {
        return full;
    }
    let (ia, oa) = (in_w as f64 / in_h as f64, out_w as f64 / out_h as f64);
    if (ia / oa - 1.0).abs() < 0.01 {
        return full;
    }
    let (w, h) = if ia > oa { (out_w as f64, out_w as f64 / ia) } else { (out_h as f64 * ia, out_h as f64) };
    let (w, h) = ((w.round() as i32) & !1, (h.round() as i32) & !1);
    let (left, top) = (((out_w as i32 - w) / 2) & !1, ((out_h as i32 - h) / 2) & !1);
    [left as f32, top as f32, w as f32, h as f32]
}

const VERTEX: &str = "#version 300 es
void main() { gl_Position = vec4(float(gl_VertexID / 2) * 4.0 - 1.0, float(gl_VertexID % 2) * 4.0 - 1.0, 0.0, 1.0); }";
// `at` is a point of the output in its pixels; the middle of a 2x2 block gives the mean of its four pixels.
const COMMON: &str = "#version 300 es
precision highp float;
uniform sampler2D source;
uniform vec4 area;
uniform vec4 size;
uniform vec4 part;
out vec4 result;
vec3 rgb(vec2 at) {
    vec2 p = (at - area.xy) / area.zw;
    return all(greaterThanEqual(p, vec2(0.0))) && all(lessThanEqual(p, vec2(1.0))) ? texture(source, part.xy + p * part.zw).rgb : vec3(0.0);
}
float luma(vec2 at) { return (16.0 + 219.0 * dot(rgb(at), vec3(0.2126, 0.7152, 0.0722))) / 255.0; }
vec2 chroma(vec2 at) {
    vec3 c = rgb(at);
    float y = dot(c, vec3(0.2126, 0.7152, 0.0722));
    return (128.0 + 224.0 * vec2((c.b - y) / 1.8556, (c.r - y) / 1.5748)) / 255.0;
}
";
const LUMA: &str = "void main() { result = vec4(luma(gl_FragCoord.xy), 0.0, 0.0, 1.0); }";
const CHROMA: &str = "void main() { result = vec4(chroma(gl_FragCoord.xy * 2.0), 0.0, 1.0); }";
// The whole NV12 picture, four of its bytes in each pixel: the only layout every driver reads back.
const PACKED: &str = "void main() {
    vec2 p = floor(gl_FragCoord.xy);
    float x = p.x * 4.0;
    if (p.y < size.y) {
        float y = p.y + 0.5;
        result = vec4(luma(vec2(x + 0.5, y)), luma(vec2(x + 1.5, y)), luma(vec2(x + 2.5, y)), luma(vec2(x + 3.5, y)));
    } else {
        float y = (p.y - size.y) * 2.0 + 1.0;
        result = vec4(chroma(vec2(x + 1.0, y)), chroma(vec2(x + 3.0, y)));
    }
}";

/// A shader over the whole of a canvas; `main` is what follows `COMMON`.
pub(crate) struct Program {
    device: Device,
    name: u32,
    area: i32,
    size: i32,
    part: i32,
}
impl Program {
    pub(crate) fn new(device: &Device, main: &str) -> Result<Self, String> {
        let gl = device.gl;
        let _current = device.enter();
        // SAFETY: plain shader set-up in the entered context.
        unsafe {
            let name = (gl.glCreateProgram)();
            for (kind, text) in [(c::VERTEX_SHADER, VERTEX.to_owned()), (c::FRAGMENT_SHADER, format!("{COMMON}{main}"))]
            {
                let shader = (gl.glCreateShader)(kind);
                let text = CString::new(text).expect("shader");
                (gl.glShaderSource)(shader, 1, &text.as_ptr(), std::ptr::null());
                (gl.glCompileShader)(shader);
                (gl.glAttachShader)(name, shader);
                (gl.glDeleteShader)(shader);
            }
            (gl.glLinkProgram)(name);
            let at = |n: &std::ffi::CStr| (gl.glGetUniformLocation)(name, n.as_ptr());
            let it = Self { device: device.clone(), name, area: at(c"area"), size: at(c"size"), part: at(c"part") };
            let mut linked = 0;
            (gl.glGetProgramiv)(name, c::LINK_STATUS, &mut linked);
            if linked == 0 {
                let (mut text, mut n) = (vec![0u8; 1024], 0);
                (gl.glGetProgramInfoLog)(name, 1024, &mut n, text.as_mut_ptr().cast());
                return Err(format!(
                    "a program for the card: {}",
                    String::from_utf8_lossy(&text[..n.clamp(0, 1024) as usize])
                ));
            }
            (gl.glUseProgram)(name);
            (gl.glUniform1i)(at(c"source"), 0);
            Ok(it)
        }
    }
    /// Draws the shown part of `from` at `area` of the canvas: left, top, width, height. `size` is the program's own.
    /// `laid`: over what is there already, with its transparency, and nothing outside of `area`.
    pub(crate) fn draw(&self, from: &Texture, into: &Canvas, area: [f32; 4], size: [f32; 2], laid: bool) {
        const BLEND: u32 = 0x0BE2;
        const ONE: u32 = 1;
        const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
        let (gl, _current) = (self.device.gl, self.device.enter());
        let (across, down) = (from.width as f32, from.height as f32);
        let [px, py, pw, ph] = from.part.map(|v| v as f32);
        let [x, y, w, h] = area;
        // SAFETY: the context is entered; every name belongs to a living object.
        unsafe {
            (gl.glBindFramebuffer)(c::FRAMEBUFFER, into.buffer);
            if laid {
                // a line around the picture lies half outside of it
                let edge = size[1].ceil();
                let (left, top) = ((x - edge).floor(), (y - edge).floor());
                let (right, bottom) = ((x + w + edge).ceil(), (y + h + edge).ceil());
                (gl.glViewport)(left as i32, top as i32, (right - left) as i32, (bottom - top) as i32);
                (gl.glEnable)(BLEND);
                (gl.glBlendFunc)(ONE, ONE_MINUS_SRC_ALPHA);
            } else {
                (gl.glViewport)(0, 0, into.texture.width as i32, into.texture.height as i32);
            }
            (gl.glUseProgram)(self.name);
            (gl.glUniform4f)(self.area, x, y, w, h);
            (gl.glUniform4f)(self.size, size[0], size[1], 0., 0.);
            (gl.glUniform4f)(self.part, px / across, py / down, pw / across, ph / down);
            (gl.glActiveTexture)(c::TEXTURE0);
            (gl.glBindTexture)(c::TEXTURE_2D, from.name);
            (gl.glDrawArrays)(c::TRIANGLES, 0, 3);
            if laid {
                (gl.glDisable)(BLEND);
            }
        }
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        let _current = self.device.enter();
        // SAFETY: its own program.
        unsafe { (self.device.gl.glDeleteProgram)(self.name) };
    }
}

/// A picture that can be drawn into.
pub struct Canvas {
    texture: Arc<Texture>,
    buffer: u32,
}
impl Canvas {
    pub fn new(texture: Texture) -> Result<Self, String> {
        let it = Self { buffer: 0, texture: Arc::new(texture) };
        let device = it.texture.device().clone();
        let (gl, _current) = (device.gl, device.enter());
        let mut it = it;
        // SAFETY: the framebuffer belongs to `it`.
        let status = unsafe {
            (gl.glGenFramebuffers)(1, &mut it.buffer);
            (gl.glBindFramebuffer)(c::FRAMEBUFFER, it.buffer);
            (gl.glFramebufferTexture2D)(c::FRAMEBUFFER, c::COLOR_ATTACHMENT0, c::TEXTURE_2D, it.texture.name, 0);
            (gl.glCheckFramebufferStatus)(c::FRAMEBUFFER)
        };
        if status != c::FRAMEBUFFER_COMPLETE {
            return Err(format!("the card cannot draw into this picture (0x{status:X})"));
        }
        Ok(it)
    }
    pub fn picture(&self) -> &Arc<Texture> {
        &self.texture
    }
    pub(super) fn buffer(&self) -> u32 {
        self.buffer
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        let device = self.texture.device().clone();
        let _current = device.enter();
        // SAFETY: its own framebuffer.
        unsafe { (device.gl.glDeleteFramebuffers)(1, &self.buffer) };
    }
}

/// The two planes of an encoder's picture.
pub struct Planes {
    pub luma: Canvas,
    pub chroma: Canvas,
}
/// One plane of an NV12 picture in memory.
pub struct Rows {
    pub data: *mut u8,
    pub pitch: usize,
}

pub struct Converter {
    device: Device,
    width: u32,
    height: u32,
    planes: Option<(Program, Program)>,
    packed: Option<(Program, Canvas)>,
}
impl Converter {
    pub fn new(device: &Device, width: u32, height: u32) -> Self {
        let (width, height) = (width & !1, height & !1);
        Self { device: device.clone(), width, height, planes: None, packed: None }
    }
    pub fn device(&self) -> &Device {
        &self.device
    }
    fn draw(&self, program: &Program, frame: &Frame, into: &Canvas) {
        let area = fit(frame.part[2], frame.part[3], self.width, self.height);
        program.draw(frame, into, area, [self.width as f32, self.height as f32], false);
    }
    /// Straight into the encoder's picture.
    pub fn convert_into(&mut self, frame: &Frame, planes: &Planes) -> Result<(), String> {
        let device = self.device.clone();
        let _current = device.enter();
        if self.planes.is_none() {
            self.planes = Some((Program::new(&device, LUMA)?, Program::new(&device, CHROMA)?));
        }
        let (luma, chroma) = self.planes.as_ref().expect("made above");
        self.draw(luma, frame, &planes.luma);
        self.draw(chroma, frame, &planes.chroma);
        // SAFETY: hands the drawing to the card before the encoder waits for it.
        unsafe { (device.gl.glFlush)() };
        check(&device, "colour conversion")
    }
    /// Towards memory, for an encoder on the processor or on another card; `unpack` puts what arrives into its frame.
    pub fn send<T>(&mut self, frame: &Frame, to: &mut Readback<T>, note: T) -> Result<(), String> {
        let device = self.device.clone();
        let _current = device.enter();
        let (across, down) = (self.width.div_ceil(4), self.height + self.height / 2);
        if self.packed.is_none() {
            let canvas = Canvas::new(Texture::new(&device, across, down)?)?;
            self.packed = Some((Program::new(&device, PACKED)?, canvas));
        }
        let (program, canvas) = self.packed.as_ref().expect("made above");
        self.draw(program, frame, canvas);
        to.send(canvas.picture(), [0, 0, across, down], note)
    }
}
/// The two planes out of what `Converter::send` sent.
/// # Safety
/// `luma` must have room for `height` rows and `chroma` for half of them, each `pitch` bytes long.
pub unsafe fn unpack(sent: &[u8], (width, height): (u32, u32), luma: Rows, chroma: Rows) {
    let (w, h) = ((width & !1) as usize, (height & !1) as usize);
    let across = w.div_ceil(4) * 4;
    for (first, rows, to) in [(0, h, luma), (h, h / 2, chroma)] {
        let from = &sent[first * across..(first + rows) * across];
        if to.pitch == across {
            std::ptr::copy_nonoverlapping(from.as_ptr(), to.data, from.len());
            continue;
        }
        for (r, line) in from.chunks_exact(across).enumerate() {
            std::ptr::copy_nonoverlapping(line.as_ptr(), to.data.add(r * to.pitch), w);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::gl::{fourcc, tests::card, tests::shared};
    use super::*;

    pub(crate) struct Nv12(Vec<u8>, Vec<u8>, usize);
    pub(crate) fn to_memory(d: &Device, frame: &Frame, w: u32, h: u32, pitch: usize) -> Nv12 {
        let mut out = Nv12(vec![0; pitch * h as usize], vec![0; pitch * h as usize / 2], pitch);
        let (y, uv) = (Rows { data: out.0.as_mut_ptr(), pitch }, Rows { data: out.1.as_mut_ptr(), pitch });
        let mut way = Readback::new(d);
        Converter::new(d, w, h).send(frame, &mut way, ()).unwrap();
        way.arrived(true, |sent, ()| unsafe { unpack(sent, (w, h), y, uv) }).unwrap().unwrap();
        out
    }
    impl Nv12 {
        pub(crate) fn at(&self, x: usize, y: usize) -> [u8; 3] {
            let uv = y / 2 * self.2 + (x & !1);
            [self.0[y * self.2 + x], self.1[uv], self.1[uv + 1]]
        }
    }
    pub(crate) fn picture(d: &Device, w: u32, h: u32, bgr: bool, colour: impl Fn(u32, u32) -> [u8; 3]) -> Frame {
        let px: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [r, g, b] = colour(x, y);
                if bgr {
                    [b, g, r, 0]
                } else {
                    [r, g, b, 0]
                }
            })
            .collect();
        let t = Texture::new(d, w, h).unwrap();
        t.upload(&px, w as usize * 4, bgr).unwrap();
        t
    }
    fn near(got: [u8; 3], want: [u8; 3]) {
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "{got:?}, expected {want:?}");
    }
    const RED: [u8; 3] = [63, 102, 240];
    const GREEN: [u8; 3] = [173, 42, 26];
    const BLUE: [u8; 3] = [32, 240, 118];
    const BLACK: [u8; 3] = [16, 128, 128];

    #[test]
    fn another_shape_gets_bars() {
        assert_eq!(fit(1920, 1080, 1280, 720), [0., 0., 1280., 720.]);
        assert_eq!(fit(3440, 1440, 1920, 1080), [0., 138., 1920., 804.]);
        assert_eq!(fit(1080, 1920, 1920, 1080), [656., 0., 608., 1080.]);
    }
    #[test]
    fn colours_are_bt709_limited_and_nothing_is_turned_over() {
        let Some(d) = card() else { return };
        for bgr in [true, false] {
            // red above, blue below on the left, white on the right
            let frame = picture(&d, 64, 32, bgr, |x, y| match (x < 32, y < 16) {
                (true, true) => [255, 0, 0],
                (true, false) => [0, 0, 255],
                _ => [255, 255, 255],
            });
            for pitch in [64, 80, 67] {
                let out = to_memory(&d, &frame, 64, 32, pitch);
                near(out.at(8, 4), RED);
                near(out.at(8, 28), BLUE);
                near(out.at(50, 4), [235, 128, 128]);
            }
        }
    }
    #[test]
    fn a_width_that_is_no_multiple_of_four_and_another_size() {
        let Some(d) = card() else { return };
        let frame = picture(&d, 204, 100, true, |x, _| if x < 102 { [0, 255, 0] } else { [255, 0, 0] });
        let out = to_memory(&d, &frame, 102, 50, 102);
        near(out.at(10, 10), GREEN);
        near(out.at(101, 49), RED);
        // the window is narrower than the clip: bars at both sides
        let out = to_memory(&d, &frame, 100, 100, 128);
        near(out.at(50, 5), BLACK);
        near(out.at(20, 50), GREEN);
        near(out.at(80, 95), BLACK);
    }
    #[test]
    fn only_the_shown_part_is_recorded() {
        let Some(d) = card() else { return };
        let mut frame = picture(&d, 128, 128, true, |x, y| if x < 64 && y < 32 { [255, 0, 0] } else { [0, 255, 0] });
        frame.show(Some([0, 0, 64, 32]));
        let out = to_memory(&d, &frame, 64, 32, 64);
        near(out.at(2, 2), RED);
        near(out.at(60, 28), RED);
        for nonsense in [Some([100, 0, 64, 32]), Some([-1, 0, 64, 32]), Some([0, 0, 0, 0]), None] {
            frame.show(nonsense);
            assert_eq!(frame.part, [0, 0, 128, 128]);
        }
    }
    #[test]
    fn a_copy_has_the_same_colours() {
        let Some(d) = card() else { return };
        for bgr in [true, false] {
            let mut frame = picture(&d, 64, 32, bgr, |x, _| if x < 32 { [255, 0, 0] } else { [0, 0, 255] });
            let whole = to_memory(&d, &frame.copy().unwrap(), 64, 32, 64);
            near(whole.at(5, 5), RED);
            near(whole.at(60, 20), BLUE);
            frame.show(Some([32, 0, 32, 32]));
            let part = frame.copy().unwrap();
            assert_eq!((part.width, part.height), (32, 32));
            near(to_memory(&d, &part, 32, 32, 32).at(2, 2), BLUE);
        }
    }
    #[test]
    fn a_shared_picture_is_the_same_picture() {
        let Some(d) = card() else { return };
        let Some((modifier, plane, _fd)) = shared(&d, 128, 64, fourcc(b"AB24")) else {
            eprintln!("skipped: this driver gives no picture away");
            return;
        };
        let import = || Texture::import(&d, (128, 64), fourcc(b"AB24"), modifier, &[plane]);
        // drawn through one name of it, read through another; the drawing is the luma of the frame
        let canvas = Canvas::new(import().unwrap()).unwrap();
        let frame = picture(&d, 128, 64, false, |x, _| if x < 64 { [255, 255, 255] } else { [0, 0, 0] });
        let c = Converter::new(&d, 128, 64);
        let _current = d.enter();
        c.draw(&Program::new(&d, LUMA).unwrap(), &frame, &canvas);
        unsafe { (d.gl.glFlush)() };
        let out = to_memory(&d, &import().unwrap(), 128, 64, 128);
        near(out.at(20, 20), [59, 105, 230]); // red of 235: the luma of white
        near(out.at(100, 50), [19, 126, 135]); // red of 16
        assert!(Texture::import(&d, (128, 64), fourcc(b"XXXX"), modifier, &[plane]).is_err());
    }
    #[test]
    fn planes_are_drawn_like_memory() {
        let Some(d) = card() else { return };
        let frame = picture(&d, 64, 32, true, |_, _| [255, 0, 0]);
        let canvas = |w, h| Canvas::new(Texture::new(&d, w, h).unwrap()).unwrap();
        let planes = Planes { luma: canvas(64, 32), chroma: canvas(32, 16) };
        Converter::new(&d, 64, 32).convert_into(&frame, &planes).unwrap();
        let read = |canvas: &Canvas| {
            let _current = d.enter();
            let mut px = [0u8; 4];
            unsafe {
                (d.gl.glBindFramebuffer)(c::FRAMEBUFFER, canvas.buffer);
                (d.gl.glReadPixels)(5, 5, 1, 1, c::RGBA, c::UNSIGNED_BYTE, px.as_mut_ptr().cast());
            }
            px
        };
        let (y, uv) = (read(&planes.luma), read(&planes.chroma));
        near([y[0], uv[0], uv[1]], RED);
    }
}
