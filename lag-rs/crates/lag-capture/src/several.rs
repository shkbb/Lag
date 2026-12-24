//! Several monitors in one picture (`lag_core::screens` says where each of them goes): each is captured on its own, and
//! whichever has something new is drawn into the common picture. A still screen costs nothing.
use crate::d3d::D3D11Context;
use crate::shade::{description, size_of_texture, texture, view, Light, Shader};
use crate::wgc::{CaptureTarget, FrameCallback, WgcCapture};
use lag_core::screens::Picture;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::*;

/// The recording does not begin before every screen has shown something, but it does not wait for ever.
const ALL_SCREENS: Duration = Duration::from_millis(700);

/// left, top, width, height
type Area = [u32; 4];
fn overlap(a: Area, b: Area) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}
/// The largest area of the screen's shape in the middle of its place.
fn fit(place: Area, w: u32, h: u32) -> Area {
    let r = crate::convert::fit_rect(w, h, place[2], place[3]);
    [place[0] + r.left as u32, place[1] + r.top as u32, (r.right - r.left) as u32, (r.bottom - r.top) as u32]
}

struct Part {
    place: Area,
    /// Where it is drawn; None: nothing has come yet.
    area: Option<Area>,
    /// Its last picture in its final size, for the parts that lie on others: they are laid on again after each change
    /// below them.
    kept: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
    is_above: bool,
}
pub struct Composer {
    device: D3D11Context,
    shader: Shader,
    /// What the common picture holds: HDR as soon as one of the screens is recorded with it.
    light: Light,
    picture: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    parts: Vec<Part>,
    since: Instant,
}
impl Composer {
    pub fn new(d: &D3D11Context, layout: &Picture, light: Light) -> Result<Self> {
        let bind = D3D11_BIND_FLAG(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0);
        let picture = texture(d, &description(layout.width, layout.height, light.format(), bind))?;
        let (target, shader) = (view(d, &picture, None)?, Shader::new(d)?);
        shader.fill(&target, [0., 0., 0., 1.]);
        let places: Vec<Area> = layout.parts.iter().map(|p| p.area).collect();
        let part = |(i, &place): (usize, &Area)| {
            let is_above = places[..i].iter().any(|&below| overlap(below, place));
            Part { place, area: None, kept: None, is_above }
        };
        let parts = places.iter().enumerate().map(part).collect();
        Ok(Self { device: d.clone(), shader, light, picture, target, parts, since: Instant::now() })
    }
    /// A new picture of a screen, `white`: how bright ordinary white is on it, if it is in HDR mode.
    /// Some: the whole picture, None while the first ones are still coming.
    pub fn draw(&mut self, i: usize, from: &ID3D11Texture2D, white: f32) -> Result<Option<&ID3D11Texture2D>> {
        let light = Light::of(from, white);
        let (w, h) = size_of_texture(from);
        let area = fit(self.parts[i].place, w, h);
        if self.parts[i].area.is_some_and(|before| before != area) {
            // the monitor has another resolution now: what it had covered comes back with everybody's next picture
            self.shader.fill(&self.target, [0., 0., 0., 1.]);
        }
        let part = &mut self.parts[i];
        let [x, y, aw, ah] = area.map(|v| v as f32);
        if part.is_above {
            if part.area != Some(area) || part.kept.is_none() {
                let bind = D3D11_BIND_RENDER_TARGET;
                let made = texture(&self.device, &description(area[2], area[3], self.light.format(), bind))?;
                let target = view(&self.device, &made, None)?;
                part.kept = Some((made, target));
            }
            let (_, target) = part.kept.as_ref().expect("made above");
            self.shader.into_part(from, light, target, self.light, [0., 0., aw, ah])?;
        } else {
            self.shader.into_part(from, light, &self.target, self.light, [x, y, aw, ah])?;
        }
        part.area = Some(area);
        // itself, if it was drawn aside, and everything that lies on something new
        let mut new: Vec<Area> = if part.is_above { Vec::new() } else { vec![area] };
        for (k, part) in self.parts.iter().enumerate().skip(i) {
            let (Some(area), Some((kept, _))) = (part.area, &part.kept) else { continue };
            if k == i || new.iter().any(|&n| overlap(n, area)) {
                // SAFETY: a texture of the area's size, inside of the picture.
                unsafe {
                    self.device.context.CopySubresourceRegion(&self.picture, 0, area[0], area[1], 0, kept, 0, None);
                }
                new.push(area);
            }
        }
        let complete = self.parts.iter().all(|p| p.area.is_some()) || self.since.elapsed() > ALL_SCREENS;
        Ok(complete.then_some(&self.picture))
    }
}

/// Starts all of the monitors (HMONITOR, in the order of the layout's parts). `light`: of the common picture.
pub fn start(
    d: &D3D11Context,
    layout: &Picture,
    monitors: &[isize],
    light: Light,
    cursor: bool,
    max_fps: i32,
    on_frame: FrameCallback,
) -> Result<Vec<WgcCapture>> {
    let both = Arc::new(Mutex::new((Composer::new(d, layout, light)?, on_frame)));
    let mut captures = Vec::new();
    for (i, &monitor) in monitors.iter().enumerate() {
        let screen = crate::hdr::screen(monitor);
        let mut capture = WgcCapture::new(CaptureTarget::Monitor(monitor), screen.is_some());
        let white = screen.map_or(0., |s| s.white);
        let both = both.clone();
        let drawn = move |from: &ID3D11Texture2D, ticks: i64| {
            let mut both = both.lock().unwrap_or_else(|e| e.into_inner());
            let (composer, on_frame) = &mut *both;
            match composer.draw(i, from, white) {
                Ok(Some(picture)) => on_frame(picture, ticks),
                Ok(None) => {}
                Err(e) => log::info!("[several] screen {i}: {}", e.message()),
            }
        };
        match capture.start(d, cursor, max_fps, Box::new(drawn), Box::new(|| {})) {
            Ok(()) => captures.push(capture),
            Err(e) => log::info!("[several] screen {i} cannot be recorded: {}", e.message()),
        }
    }
    if captures.is_empty() {
        return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "no screen can be recorded"));
    }
    Ok(captures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lag_core::screens;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    fn plain(d: &D3D11Context, w: u32, h: u32, bgra: u32) -> ID3D11Texture2D {
        let desc = description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE);
        let t = texture(d, &desc).unwrap();
        let px = vec![bgra; (w * h) as usize];
        unsafe { d.context.UpdateSubresource(&t, 0, None, px.as_ptr().cast(), w * 4, 0) };
        t
    }
    fn read(d: &D3D11Context, t: &ID3D11Texture2D, at: &[(u32, u32)]) -> Vec<u32> {
        let (w, h) = size_of_texture(t);
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_FLAG(0))
        };
        let staging = texture(d, &desc).unwrap();
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            d.context.CopyResource(&staging, t);
            d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let px = |&(x, y): &(u32, u32)| {
                *(m.pData as *const u8).add((y * m.RowPitch + x * 4) as usize).cast::<u32>() | 0xff00_0000
            };
            at.iter().map(px).collect()
        }
    }
    const RED: u32 = 0xffff_0000;
    const GREEN: u32 = 0xff00_ff00;
    const BLUE: u32 = 0xff00_00ff;
    const BLACK: u32 = 0xff00_0000;

    /// Made-up screens (none of the PC's own is captured): the places, the order, and what lies on top stays there.
    #[test]
    fn screens_are_put_together() {
        let d = D3D11Context::new(-1).unwrap();
        let screen =
            |id: &str, x, width, height| screens::Screen { id: id.into(), x, y: 0, width, height, is_primary: x == 0 };
        let all = [screen("a", 0, 1280, 720), screen("b", 1280, 640, 480)];
        let layout = |layout| screens::arrange(&all, &screens::Choice { layout, ..Default::default() }).unwrap();

        let beside = layout(screens::Layout::Desk);
        let mut c = Composer::new(&d, &beside, Light::Sdr).unwrap();
        assert!(c.draw(0, &plain(&d, 1280, 720, RED), 0.).unwrap().is_none(), "the other screen is not there yet");
        let whole = c.draw(1, &plain(&d, 640, 480, GREEN), 0.).unwrap().unwrap().clone();
        assert_eq!(size_of_texture(&whole), (1920, 720));
        let at = [(5, 5), (1275, 715), (1285, 5), (1915, 475), (1500, 600)];
        assert_eq!(read(&d, &whole, &at), [RED, RED, GREEN, GREEN, BLACK]);

        let above = layout(screens::Layout::Inset);
        let mut c = Composer::new(&d, &above, Light::Sdr).unwrap();
        let [x, y, w, h] = above.parts[1].area;
        c.draw(1, &plain(&d, 640, 480, GREEN), 0.).unwrap();
        let at = [(5, 5), (x + w / 2, y + h / 2), (x + 1, y + 1), (x - 2, y + 5)];
        let whole = c.draw(0, &plain(&d, 1280, 720, RED), 0.).unwrap().unwrap().clone();
        assert_eq!(read(&d, &whole, &at), [RED, GREEN, GREEN, RED]);
        // only the big one changes, then only the small one
        c.draw(0, &plain(&d, 1280, 720, BLUE), 0.).unwrap();
        assert_eq!(read(&d, &whole, &at), [BLUE, GREEN, GREEN, BLUE]);
        c.draw(1, &plain(&d, 640, 480, RED), 0.).unwrap();
        assert_eq!(read(&d, &whole, &at), [BLUE, RED, RED, BLUE]);
        // another resolution, of another shape: it keeps its shape inside of its place
        c.draw(1, &plain(&d, 480, 480, GREEN), 0.).unwrap();
        c.draw(0, &plain(&d, 1280, 720, BLUE), 0.).unwrap();
        assert_eq!(read(&d, &whole, &at), [BLUE, GREEN, BLUE, BLUE]);
    }
    /// A fine pattern made small keeps its mean brightness: no pixel is left out.
    #[test]
    fn a_small_screen_is_not_ragged() {
        let d = D3D11Context::new(-1).unwrap();
        let px: Vec<u32> = (0..1600 * 1600u32).map(|p| if (p % 1600) % 4 == 0 { 0xffff_ffff } else { BLACK }).collect();
        let from = plain(&d, 1600, 1600, BLACK);
        unsafe { d.context.UpdateSubresource(&from, 0, None, px.as_ptr().cast(), 1600 * 4, 0) };
        let area = |w| Picture { width: w, height: w, parts: vec![screens::Part { screen: 0, area: [0, 0, w, w] }] };
        let mut c = Composer::new(&d, &area(400), Light::Sdr).unwrap();
        let small = c.draw(0, &from, 0.).unwrap().unwrap().clone();
        for px in read(&d, &small, &[(10, 10), (11, 10), (12, 200), (399, 399)]) {
            let grey = px & 0xff;
            assert!((44..=84).contains(&grey), "{px:08x}");
        }
    }
}
