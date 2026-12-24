//! Several screens in one picture, the counterpart of `../several.rs`: whichever has something new is drawn into the
//! common picture, where `lag_core::screens` puts it.
use super::{
    convert::{fit, Canvas, Program},
    gl::{c, check, Device, Frame, Texture},
};
use lag_core::screens::Picture;

/// A screen made small keeps every line: up to 4x4 places of it are looked at for one of the picture.
const COPY: &str = "void main() {
    vec2 at = gl_FragCoord.xy - area.xy;
    if (any(lessThan(at, vec2(0.0))) || any(greaterThan(at, area.zw))) discard;
    ivec2 n = ivec2(clamp(ceil(part.zw * vec2(textureSize(source, 0)) / area.zw / 2.0 - 0.01), 1.0, 4.0));
    vec3 sum = vec3(0.0);
    for (int y = 0; y < n.y; y++)
        for (int x = 0; x < n.x; x++) {
            vec2 p = (floor(at) + (vec2(x, y) + 0.5) / vec2(n)) / area.zw;
            sum += texture(source, part.xy + p * part.zw).rgb;
        }
    result = vec4(sum / float(n.x * n.y), 1.0);
}";

/// left, top, width, height
type Area = [u32; 4];
fn overlap(a: Area, b: Area) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

struct Part {
    place: Area,
    /// Where it is drawn; None: nothing has come yet.
    area: Option<Area>,
    /// Its last picture in its final size, for the parts that lie on others: they are laid on again after each change
    /// below them.
    kept: Option<Canvas>,
    is_above: bool,
}
pub struct Composer {
    device: Device,
    program: Program,
    whole: Canvas,
    parts: Vec<Part>,
}
impl Composer {
    pub fn new(device: &Device, layout: &Picture) -> Result<Self, String> {
        let whole = Canvas::new(Texture::new(device, layout.width, layout.height)?)?;
        whole.clear();
        let places: Vec<Area> = layout.parts.iter().map(|p| p.area).collect();
        let part = |(i, &place): (usize, &Area)| {
            let is_above = places[..i].iter().any(|&below| overlap(below, place));
            Part { place, area: None, kept: None, is_above }
        };
        let parts = places.iter().enumerate().map(part).collect();
        Ok(Self { device: device.clone(), program: Program::new(device, COPY)?, whole, parts })
    }
    pub fn picture(&self) -> &Frame {
        self.whole.picture()
    }
    /// A new picture of a screen (its place in the layout's parts): the whole picture.
    pub fn draw(&mut self, i: usize, from: &Frame) -> Result<&Frame, String> {
        let device = self.device.clone();
        let _current = device.enter();
        let (w, h) = from.shown();
        let place = self.parts[i].place;
        let [x, y, aw, ah] = fit(w, h, place[2], place[3]).map(|v| v as u32);
        let area = [place[0] + x, place[1] + y, aw.max(1), ah.max(1)];
        if self.parts[i].area.is_some_and(|before| before != area) {
            // the screen has another resolution now: what it had covered comes back with everybody's next picture
            self.whole.clear();
        }
        let part = &mut self.parts[i];
        let at = area.map(|v| v as f32);
        if part.is_above {
            if part.area != Some(area) || part.kept.is_none() {
                part.kept = Some(Canvas::new(Texture::new(&device, area[2], area[3])?)?);
            }
            let kept = part.kept.as_ref().expect("made above");
            self.program.draw(from, kept, [0., 0., at[2], at[3]], [0.; 2], true);
        } else {
            self.program.draw(from, &self.whole, at, [0.; 2], true);
        }
        part.area = Some(area);
        // itself, if it was drawn aside, and everything that lies on something new
        let mut new: Vec<Area> = if part.is_above { Vec::new() } else { vec![area] };
        for (k, part) in self.parts.iter().enumerate().skip(i) {
            let (Some(area), Some(kept)) = (part.area, &part.kept) else { continue };
            if k == i || new.iter().any(|&n| overlap(n, area)) {
                self.program.draw(kept.picture(), &self.whole, area.map(|v| v as f32), [0.; 2], true);
                new.push(area);
            }
        }
        // SAFETY: hands the drawing to the card.
        unsafe { (device.gl.glFlush)() };
        check(&device, "several screens")?;
        Ok(self.whole.picture())
    }
}
impl Canvas {
    fn clear(&self) {
        let device = self.picture().device().clone();
        let _current = device.enter();
        // SAFETY: its own framebuffer in the entered context.
        unsafe {
            (device.gl.glBindFramebuffer)(c::FRAMEBUFFER, self.buffer());
            (device.gl.glClearColor)(0., 0., 0., 1.);
            (device.gl.glClear)(0x4000);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        convert::tests::{picture, to_memory},
        gl::tests::card,
    };
    use super::*;
    use lag_core::screens;

    /// The same as on Windows (`crate::several`): the places, the order, and what lies on top stays there.
    #[test]
    fn screens_are_put_together() {
        let Some(d) = card() else { return };
        let screen = |id: &str, x, width, height| screens::Screen {
            id: id.into(),
            x,
            y: 0,
            width,
            height,
            is_primary: x == 0,
        };
        let all = [screen("a", 0, 1280, 720), screen("b", 1280, 640, 480)];
        let layout = |layout| screens::arrange(&all, &screens::Choice { layout, ..Default::default() }).unwrap();
        let plain = |w, h, colour| picture(&d, w, h, true, move |_, _| colour);
        const RED: [u8; 3] = [255, 0, 0];
        const GREEN: [u8; 3] = [0, 255, 0];
        const BLUE: [u8; 3] = [0, 0, 255];
        const BLACK: [u8; 3] = [0, 0, 0];
        let same = |whole: &Frame, at: &[(u32, u32)], want: &[[u8; 3]]| {
            let nv12 = to_memory(&d, whole, whole.width, whole.height, whole.width as usize);
            for (&(x, y), want) in at.iter().zip(want) {
                let expected = to_memory(&d, &plain(16, 16, *want), 16, 16, 16).at(8, 8);
                let got = nv12.at(x as usize, y as usize);
                assert!(got.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3), "{x},{y}: {got:?}, not {expected:?}");
            }
        };

        let mut c = Composer::new(&d, &layout(screens::Layout::Desk)).unwrap();
        c.draw(0, &plain(1280, 720, RED)).unwrap();
        let whole = c.draw(1, &plain(640, 480, GREEN)).unwrap();
        assert_eq!((whole.width, whole.height), (1920, 720));
        let at = [(5, 5), (1275, 715), (1285, 5), (1915, 475), (1500, 600)];
        same(whole, &at, &[RED, RED, GREEN, GREEN, BLACK]);

        let above = layout(screens::Layout::Inset);
        let mut c = Composer::new(&d, &above).unwrap();
        let [x, y, w, h] = above.parts[1].area;
        let at = [(5, 5), (x + w / 2, y + h / 2), (x + 3, y + 3), (x - 4, y + 5)];
        c.draw(1, &plain(640, 480, GREEN)).unwrap();
        same(c.draw(0, &plain(1280, 720, RED)).unwrap(), &at, &[RED, GREEN, GREEN, RED]);
        // only the big one changes, then only the small one
        same(c.draw(0, &plain(1280, 720, BLUE)).unwrap(), &at, &[BLUE, GREEN, GREEN, BLUE]);
        same(c.draw(1, &plain(640, 480, RED)).unwrap(), &at, &[BLUE, RED, RED, BLUE]);
        // another resolution, of another shape: it keeps its shape inside of its place
        c.draw(1, &plain(480, 480, GREEN)).unwrap();
        same(c.draw(0, &plain(1280, 720, BLUE)).unwrap(), &at, &[BLUE, GREEN, BLUE, BLUE]);
    }
    /// The first row stays the first, and a fine pattern made small keeps its mean brightness.
    #[test]
    fn a_small_screen_is_not_ragged_or_turned_over() {
        let Some(d) = card() else { return };
        let one = |w| Picture { width: w, height: w, parts: vec![screens::Part { screen: 0, area: [0, 0, w, w] }] };
        let lines = picture(&d, 1600, 1600, true, |x, _| [if x % 4 == 0 { 255 } else { 0 }; 3]);
        let mut c = Composer::new(&d, &one(400)).unwrap();
        let small = to_memory(&d, c.draw(0, &lines).unwrap(), 400, 400, 400);
        for (x, y) in [(10, 10), (11, 10), (12, 200), (399, 399)] {
            assert!((54..=88).contains(&small.at(x, y)[0]), "{:?}", small.at(x, y));
        }
        let half = picture(&d, 400, 400, true, |_, y| [if y < 100 { 255 } else { 0 }; 3]);
        let same = to_memory(&d, c.draw(0, &half).unwrap(), 400, 400, 400);
        assert!(same.at(200, 40)[0] > 230 && same.at(200, 360)[0] < 20);
    }
}
