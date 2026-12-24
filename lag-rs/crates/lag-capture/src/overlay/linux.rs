//! `OverlayCompositor` on Linux, with the look of the Windows one (`windows.rs`): the panels are painted in memory when
//! they change and laid over a copy of the frame on the card.
use super::{
    keystroke::KeystrokeTracker, stats::SystemStatsSampler, stats_text, webcam::WebcamCaptureSource, OverlayOptions,
    KEY_ROWS,
};
use crate::linux::{
    convert::{Canvas, Program},
    gl::{Device, Texture},
};
use ab_glyph::{Font, FontRef, Glyph, ScaleFont};
use std::sync::Arc;
use tiny_skia::{
    Color, FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Stroke, Transform,
};

const SAME: &str = "void main() { result = vec4(rgb(gl_FragCoord.xy), 1.0); }";
// `size`: the radius of the corners and the thickness of the line around, for a picture without transparency
const LAYER: &str = "void main() {
    vec2 at = gl_FragCoord.xy - area.xy;
    vec4 c = texture(source, clamp(at / area.zw, 0.0, 1.0));
    if (size.x > 0.0) {
        vec2 q = abs(at - area.zw * 0.5) - area.zw * 0.5 + size.x;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - size.x;
        float line = clamp(0.5 - (abs(d) - size.y * 0.5), 0.0, 1.0) * 0.35;
        c = vec4(c.rgb, 1.0) * clamp(0.5 - d, 0.0, 1.0);
        c = vec4(line) + c * (1.0 - line);
    } else if (any(lessThan(at, vec2(0.0))) || any(greaterThan(at, area.zw))) {
        c = vec4(0.0);
    }
    result = c;
}";
const IDLE: [f32; 4] = [0.06, 0.065, 0.085, 0.62];
const ACTIVE: [f32; 4] = [0.133, 0.827, 0.933, 1.];
const TEXT: [f32; 4] = [1., 1., 1., 0.85];
const ACTIVE_TEXT: [f32; 4] = [0.04, 0.05, 0.06, 1.];
const OUTLINE: [f32; 4] = [1., 1., 1., 0.28];

/// A painted panel on the card; the place is in pixels of the frame.
struct Panel<K> {
    /// What it shows and the size of the frame it was painted for.
    of: (K, (u32, u32)),
    texture: Texture,
    x: f32,
    y: f32,
}
impl<K: PartialEq> Panel<K> {
    /// The panel in `slot`, painted anew when it shows something else.
    fn update<'a>(
        slot: &'a mut Option<Self>,
        device: &Device,
        of: (K, (u32, u32)),
        paint: impl FnOnce(&K) -> Option<Painting>,
    ) -> Result<Option<&'a Self>, String> {
        if slot.as_ref().is_none_or(|p| p.of != of) {
            let Some(painting) = paint(&of.0) else { return Ok(None) };
            let (width, height) = (painting.map.width(), painting.map.height());
            let old = slot.take().map(|p| p.texture).filter(|t| (t.width, t.height) == (width, height));
            let texture = old.map_or_else(|| Texture::new(device, width, height), Ok)?;
            texture.upload(painting.map.data(), width as usize * 4, false)?;
            *slot = Some(Self { of, texture, x: painting.x, y: painting.y });
        }
        Ok(slot.as_ref())
    }
}
struct Target {
    canvas: Canvas,
    same: Program,
    layer: Program,
}
/// Used by the capture thread only. None = the frame stays as it is.
pub struct OverlayCompositor {
    device: Device,
    opts: OverlayOptions,
    webcam: Option<WebcamCaptureSource>,
    camera: Option<Texture>,
    cam_buffer: Vec<u8>,
    cam_seq: u64,
    keys: Option<KeystrokeTracker>,
    stats: Option<SystemStatsSampler>,
    font: FontRef<'static>,
    target: Option<Target>,
    keys_panel: Option<Panel<Vec<(String, f32)>>>,
    stats_panel: Option<Panel<String>>,
    error_logged: bool,
}
impl OverlayCompositor {
    pub fn new(device: &Device, opts: OverlayOptions) -> Result<Self, String> {
        let webcam = opts.webcam_enabled.then(|| {
            let camera = WebcamCaptureSource::start(opts.webcam_device_id.as_deref(), opts.webcam_format);
            camera.map_err(|e| log::info!("[Overlay] webcam unavailable ({e}) — recording without it.")).ok()
        });
        let keys = opts
            .keys_enabled
            .then(|| KeystrokeTracker::new().map_err(|e| log::info!("[Overlay] no keys to show: {e}.")).ok());
        let stats = if opts.stats_enabled { Some(SystemStatsSampler::new()?) } else { None };
        // the interface's font, so that nothing depends on the fonts of the system
        let font = include_bytes!("../../../lag-app/ui/fonts/Inter-SemiBold.ttf");
        let it = Self {
            device: device.clone(),
            webcam: webcam.flatten(),
            camera: None,
            cam_buffer: Vec::new(),
            cam_seq: 0,
            keys: keys.flatten(),
            stats,
            font: FontRef::try_from_slice(font).map_err(|e| e.to_string())?,
            target: None,
            keys_panel: None,
            stats_panel: None,
            error_logged: false,
            opts,
        };
        let on = (it.webcam.is_some(), it.keys.is_some(), it.stats.is_some());
        log::info!("[Overlay] compositor ready (webcam={}, keys={}, stats={}).", on.0, on.1, on.2);
        Ok(it)
    }
    pub fn compose(&mut self, frame: &Texture) -> Result<Option<Arc<Texture>>, String> {
        let composed = self.try_compose(frame);
        if let Err(e) = &composed {
            if !std::mem::replace(&mut self.error_logged, true) {
                log::info!("[Overlay] compose failed, passing frames through: {e}");
            }
            return Ok(None);
        }
        composed
    }
    fn try_compose(&mut self, frame: &Texture) -> Result<Option<Arc<Texture>>, String> {
        self.poll_webcam()?;
        if let Some(stats) = &self.stats {
            stats.count_frame();
        }
        if self.camera.is_none() && self.keys.is_none() && self.stats.is_none() {
            return Ok(None);
        }
        let device = self.device.clone();
        let _current = device.enter();
        let size @ (width, height) = frame.shown();
        if self.target.as_ref().is_none_or(|t| (t.canvas.picture().width, t.canvas.picture().height) != size) {
            self.target = Some(Target {
                canvas: Canvas::new(Texture::new(&device, width, height)?)?,
                same: Program::new(&device, SAME)?,
                layer: Program::new(&device, LAYER)?,
            });
        }
        let (fw, fh) = (width as f32, height as f32);
        let target = self.target.as_ref().expect("made above");
        target.same.draw(frame, &target.canvas, [0., 0., fw, fh], [0.; 2], false);
        if let Some(camera) = &self.camera {
            let unit = fh / 1080.;
            let (w, h) = camera.shown();
            let bh = self.opts.webcam_scale as f32 * fh;
            let bw = bh * w as f32 / h.max(1) as f32;
            let (x, y) = place((fw, fh), (bw, bh), (self.opts.webcam_x, self.opts.webcam_y));
            target.layer.draw(camera, &target.canvas, [x, y, bw, bh], [14. * unit, 2. * unit], true);
        }
        let lay = |panel: &Texture, x, y| {
            let area = [x, y, panel.width as f32, panel.height as f32];
            target.layer.draw(panel, &target.canvas, area, [0.; 2], true);
        };
        if let Some(keys) = &mut self.keys {
            let paint = |pressed: &Vec<_>| paint_keys(&self.font, &self.opts, (fw, fh), pressed);
            if let Some(p) = Panel::update(&mut self.keys_panel, &device, (keys.snapshot(), size), paint)? {
                lay(&p.texture, p.x, p.y);
            }
        }
        if let Some(stats) = &self.stats {
            let text = stats_text(stats.current(), self.opts.stats_detail);
            let paint = |text: &String| paint_stats(&self.font, &self.opts, (fw, fh), text);
            if let Some(p) = Panel::update(&mut self.stats_panel, &device, (text, size), paint)? {
                lay(&p.texture, p.x, p.y);
            }
        }
        crate::linux::gl::check(&device, "drawing the overlays")?;
        Ok(Some(target.canvas.picture().clone()))
    }
    fn poll_webcam(&mut self) -> Result<(), String> {
        let Some(webcam) = &self.webcam else { return Ok(()) };
        let Some((width, height)) = webcam.try_copy_latest(&mut self.cam_buffer, &mut self.cam_seq) else {
            return Ok(());
        };
        if self.camera.as_ref().is_none_or(|c| (c.width, c.height) != (width, height)) {
            self.camera = Some(Texture::new(&self.device, width, height)?);
        }
        let camera = self.camera.as_ref().expect("made above");
        camera.upload(&self.cam_buffer, width as usize * 4, false)
    }
}
/// The top left corner of something that stands at this share of the free room.
fn place(frame: (f32, f32), size: (f32, f32), at: (f64, f64)) -> (f32, f32) {
    let along = |room: f32, size: f32, at: f64| (at * f64::from((room - size).max(0.))) as f32;
    (along(frame.0, size.0, at.0), along(frame.1, size.1, at.1))
}

/// A picture in memory whose drawing calls take the coordinates of the frame.
struct Painting {
    map: Pixmap,
    x: f32,
    y: f32,
}
impl Painting {
    /// Room for this box and for the half of a line that lies outside of it.
    fn new(x: f32, y: f32, w: f32, h: f32) -> Option<Self> {
        let (left, top) = ((x - 2.).floor(), (y - 2.).floor());
        let (right, bottom) = ((x + w + 2.).ceil(), (y + h + 2.).ceil());
        Some(Self { map: Pixmap::new((right - left) as u32, (bottom - top) as u32)?, x: left, y: top })
    }
    fn at(&self) -> Transform {
        Transform::from_translate(-self.x, -self.y)
    }
    fn fill(&mut self, path: &Path, colour: [f32; 4], mask: Option<&Mask>) {
        self.map.fill_path(path, &paint(colour), FillRule::Winding, self.at(), mask);
    }
    fn line(&mut self, path: &Path, colour: [f32; 4], width: f32, mask: Option<&Mask>) {
        let stroke = Stroke { width, ..Default::default() };
        self.map.stroke_path(path, &paint(colour), &stroke, self.at(), mask);
    }
    /// `middle`: the text's middle; `size`: the font's size in pixels.
    fn text(&mut self, font: &FontRef, text: &str, size: f32, middle: (f32, f32), colour: [f32; 4]) {
        let scale = em(font, size);
        let font = font.as_scaled(scale);
        let baseline = middle.1 + (font.ascent() + font.descent()) / 2. - self.y;
        let mut x = middle.0 - width(font.font, text, size) / 2. - self.x;
        let (across, down) = (self.map.width() as i32, self.map.height() as i32);
        let pixels = self.map.pixels_mut();
        for letter in text.chars() {
            let id = font.glyph_id(letter);
            let glyph: Glyph = id.with_scale_and_position(scale, ab_glyph::point(x, baseline));
            x += font.h_advance(id);
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let corner = outline.px_bounds().min;
            outline.draw(|dx, dy, cover| {
                let (px, py) = (corner.x as i32 + dx as i32, corner.y as i32 + dy as i32);
                if (0..across).contains(&px) && (0..down).contains(&py) {
                    let pixel = &mut pixels[(py * across + px) as usize];
                    *pixel = over(*pixel, colour, cover.clamp(0., 1.));
                }
            });
        }
    }
}
fn over(below: PremultipliedColorU8, colour: [f32; 4], cover: f32) -> PremultipliedColorU8 {
    let alpha = colour[3] * cover;
    let mix = |below: u8, above: f32| (above * alpha * 255. + f32::from(below) * (1. - alpha)).round().min(255.) as u8;
    let a = mix(below.alpha(), 1.);
    let one = |below, above| mix(below, above).min(a);
    PremultipliedColorU8::from_rgba(
        one(below.red(), colour[0]),
        one(below.green(), colour[1]),
        one(below.blue(), colour[2]),
        a,
    )
    .unwrap_or(below)
}
fn paint(colour: [f32; 4]) -> Paint<'static> {
    let [r, g, b, a] = colour;
    let mut paint = Paint { anti_alias: true, ..Default::default() };
    paint.set_color(Color::from_rgba(r, g, b, a.clamp(0., 1.)).unwrap_or(Color::TRANSPARENT));
    paint
}
/// The size of a font is that of its em, as on Windows; `ab_glyph` counts from the lowest to the highest letter.
fn em(font: &FontRef, size: f32) -> ab_glyph::PxScale {
    let units = font.units_per_em().unwrap_or(1000.);
    ab_glyph::PxScale::from(size * font.height_unscaled() / units)
}
fn width(font: &FontRef, text: &str, size: f32) -> f32 {
    let font = font.as_scaled(em(font, size));
    text.chars().map(|c| font.h_advance(font.glyph_id(c))).sum()
}
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.).min(h / 2.);
    // a quarter of a circle as a curve
    let k = r * 0.447_715_3;
    let (right, bottom) = (x + w, y + h);
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(right - r, y);
    p.cubic_to(right - k, y, right, y + k, right, y + r);
    p.line_to(right, bottom - r);
    p.cubic_to(right, bottom - k, right - k, bottom, right - r, bottom);
    p.line_to(x + r, bottom);
    p.cubic_to(x + k, bottom, x, bottom - k, x, bottom - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}
fn segment(from: (f32, f32), to: (f32, f32)) -> Option<Path> {
    let mut p = PathBuilder::new();
    p.move_to(from.0, from.1);
    p.line_to(to.0, to.1);
    p.finish()
}

fn paint_keys(font: &FontRef, opts: &OverlayOptions, frame: (f32, f32), pressed: &[(String, f32)]) -> Option<Painting> {
    let opacity = |key: &str| pressed.iter().find(|(s, _)| s == key).map_or(0., |(_, v)| *v);
    let active = |act: f32| [ACTIVE[0], ACTIVE[1], ACTIVE[2], act];
    let unit = frame.1 / 1080.;
    let ku = opts.keys_scale as f32 * frame.1 / 5.47;
    let gap = ku / 8.5;
    let font_size = (ku * 0.38).max(6.);
    let kbw = KEY_ROWS.iter().map(|r| r.iter().map(|k| k.2 * ku + gap).sum::<f32>() - gap).fold(0., f32::max);
    let kbh = 5. * (ku + gap) - gap;
    let (mw, mh, mg) = (1.82 * ku, 2.82 * ku, 0.41 * ku);
    let (bw, bh) = (kbw + mg + mw, kbh.max(mh));
    let (bx, by) = place(frame, (bw, bh), (opts.keys_x, opts.keys_y));
    let mut to = Painting::new(bx, by, bw, bh)?;
    let mut y = by + (bh - kbh) / 2.;
    for row in KEY_ROWS {
        let mut x = bx;
        for &(id, label, w) in *row {
            let key = rounded(x, y, w * ku, ku, ku * 0.15)?;
            let act = opacity(id);
            to.fill(&key, IDLE, None);
            if act > 0. {
                to.fill(&key, active(act), None);
            }
            to.line(&key, OUTLINE, unit, None);
            let colour = if act > 0.5 { ACTIVE_TEXT } else { TEXT };
            to.text(font, label, font_size, (x + w * ku / 2., y + ku / 2.), colour);
            x += w * ku + gap;
        }
        y += ku + gap;
    }
    let (mx, my) = (bx + kbw + mg, by + (bh - mh) / 2.);
    let body = rounded(mx, my, mw, mh, mw * 0.42)?;
    let split = my + mh * 0.42;
    let middle = mx + mw / 2.;
    let mut inside = Mask::new(to.map.width(), to.map.height())?;
    inside.fill_path(&body, FillRule::Winding, true, to.at());
    to.fill(&body, IDLE, None);
    for (id, left) in [("LMB", mx), ("RMB", middle)] {
        let act = opacity(id);
        if act > 0. {
            let half = PathBuilder::from_rect(Rect::from_xywh(left, my, mw / 2., split - my)?);
            to.fill(&half, active(act), Some(&inside));
        }
    }
    to.line(&segment((middle, my), (middle, split))?, OUTLINE, unit, Some(&inside));
    to.line(&segment((mx, split), (mx + mw, split))?, OUTLINE, unit, Some(&inside));
    let ww = 9. * unit;
    let wheel = rounded(middle - ww / 2., my + 12. * unit, ww, 24. * unit, ww / 2.)?;
    to.fill(&wheel, IDLE, None);
    let act = opacity("MMB");
    if act > 0. {
        to.fill(&wheel, active(act), None);
    }
    to.line(&wheel, OUTLINE, unit, None);
    to.line(&body, OUTLINE, 1.5 * unit, None);
    Some(to)
}
fn paint_stats(font: &FontRef, opts: &OverlayOptions, frame: (f32, f32), text: &str) -> Option<Painting> {
    let ph = opts.stats_scale as f32 * frame.1;
    let size = (ph * 0.52).max(6.);
    let pw = width(font, text, size) + ph * 0.9;
    let (x, y) = place(frame, (pw, ph), (opts.stats_x, opts.stats_y));
    let mut to = Painting::new(x, y, pw, ph)?;
    let panel = rounded(x, y, pw, ph, ph * 0.22)?;
    to.fill(&panel, IDLE, None);
    to.line(&panel, OUTLINE, 1., None);
    to.text(font, text, size, (x + pw / 2., y + ph / 2.), TEXT);
    Some(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::{
        convert::tests::{picture, to_memory},
        gl::tests::card,
    };

    fn compositor(device: &Device, opts: OverlayOptions) -> OverlayCompositor {
        OverlayCompositor::new(device, opts).unwrap()
    }
    #[test]
    fn a_pressed_key_is_lit() {
        let opts = OverlayOptions { keys_x: 0., keys_y: 0., ..Default::default() };
        let font = FontRef::try_from_slice(include_bytes!("../../../lag-app/ui/fonts/Inter-SemiBold.ttf")).unwrap();
        let pressed = [("W".to_owned(), 1.), ("LMB".to_owned(), 0.5)];
        let keys = paint_keys(&font, &opts, (1920., 1080.), &pressed).unwrap();
        let at = |x: f32, y: f32| {
            let p = keys.map.pixel((x - keys.x) as u32, (y - keys.y) as u32).unwrap().demultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        };
        let ku = 0.2 * 1080. / 5.47;
        let row = |n: f32| (ku + ku / 8.5) * n + ku * 0.2;
        assert_eq!(at(ku * (1.4 + 1. + 2.5 / 8.5) + 6., row(1.)), [34, 211, 238, 255], "W");
        let free = at(ku * (1.4 + 2. + 3.5 / 8.5) + 6., row(1.));
        assert!(free[2] < 30 && (150..170).contains(&free[3]), "E: {free:?}");
        let mouse = keys.x + keys.map.width() as f32 - 2. - 1.82 * ku;
        let top = (5.47 - 2.82) / 2. * ku;
        let (left, right) = (at(mouse + ku * 0.6, top + ku * 0.9), at(mouse + ku * 1.3, top + ku * 0.9));
        assert!(left[1] > 100 && left[3] > 200, "the left button, half gone: {left:?}");
        assert!(right[1] < 30, "the right button: {right:?}");
        // the round body cuts the button off
        assert_eq!(at(mouse + 3., top + 3.)[3], 0);
    }
    #[test]
    fn panels_lie_over_a_copy_of_the_frame() {
        let Some(device) = card() else { return };
        let _current = device.enter();
        let frame = picture(&device, 1280, 720, false, |_, _| [255, 255, 255]);
        let opts =
            OverlayOptions { stats_enabled: true, stats_x: 0., stats_y: 0., stats_scale: 0.2, ..Default::default() };
        let mut it = compositor(&device, opts);
        let composed = it.compose(&frame).unwrap().expect("a frame with the load");
        let (new, old) = (to_memory(&device, &composed, 1280, 720, 1280), to_memory(&device, &frame, 1280, 720, 1280));
        // 0.62 of nearly black over white
        assert!((95..125).contains(&new.at(20, 72)[0]), "{:?}", new.at(20, 72));
        assert_eq!(new.at(1200, 600), old.at(1200, 600), "beside the panel");
        assert_eq!(old.at(20, 72)[0], 235, "the frame itself stays");
        assert!(compositor(&device, OverlayOptions::default()).compose(&frame).unwrap().is_none());
    }
    #[test]
    fn a_camera_has_round_corners() {
        let Some(device) = card() else { return };
        let _current = device.enter();
        let frame = picture(&device, 1920, 1080, false, |_, _| [0, 0, 0]);
        let mut it = compositor(&device, OverlayOptions { webcam_x: 0., webcam_y: 0., ..Default::default() });
        it.camera = Some(picture(&device, 640, 360, false, |_, _| [255, 0, 0]));
        let started = std::time::Instant::now();
        let composed = it.compose(&frame).unwrap().expect("a frame with the camera");
        let out = to_memory(&device, &composed, 1920, 1080, 1920);
        println!("a frame with the camera: {:?}", started.elapsed());
        // the first one also makes the programs
        let started = std::time::Instant::now();
        for _ in 0..50 {
            it.compose(&frame).unwrap();
        }
        to_memory(&device, &composed, 1920, 1080, 1920);
        println!("later ones: {:?}", started.elapsed() / 50);
        assert_eq!(out.at(0, 0)[0], 16, "outside of the corner");
        assert_eq!(out.at(100, 100), [63, 102, 240]);
        assert!(out.at(200, 0)[0] > 90, "the line around: {:?}", out.at(200, 0));
        assert_eq!(out.at(600, 100)[0], 16, "beside the camera");
    }
}
