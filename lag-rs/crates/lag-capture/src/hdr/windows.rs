//! Which monitors show HDR right now, and how bright they are. Windows is only asked again when something about the
//! screens has changed, so looking every other second costs nothing.
use super::{Screen, USUAL_WHITE};
use crate::d3d::D3D11Context;
use crate::shade::{self, Light, Shader};
use crate::wgc::{CaptureTarget, WgcCapture};
use lag_ffi::media::Hdr10;
use std::sync::Mutex;
use windows::core::Interface;
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};

struct Look {
    factory: IDXGIFactory1,
    /// HMONITOR of every monitor in HDR mode.
    screens: Vec<(isize, Screen)>,
}
// SAFETY: DXGI factories are free-threaded, and this one is only used under the lock.
unsafe impl Send for Look {}
static LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// Asks Windows anew at the next look: the brightness of ordinary windows changes without a sign.
pub fn forget() {
    *lock() = None;
}
fn lock() -> std::sync::MutexGuard<'static, Option<Look>> {
    LOOK.lock().unwrap_or_else(|e| e.into_inner())
}
fn look<T>(read: impl FnOnce(&[(isize, Screen)]) -> T) -> T {
    let mut last = lock();
    // SAFETY: plain query.
    if !last.as_ref().is_some_and(|l| unsafe { l.factory.IsCurrent() }.as_bool()) {
        *last = ask().inspect_err(|e| log::info!("[hdr] {}", e.message())).ok();
    }
    read(last.as_ref().map_or(&[], |l| &l.screens))
}
/// None: an ordinary picture.
pub fn screen(monitor: isize) -> Option<Screen> {
    look(|all| all.iter().find(|(m, _)| *m == monitor).map(|(_, s)| *s))
}
/// Whether any monitor of this PC shows HDR.
pub fn is_on() -> bool {
    look(|all| !all.is_empty())
}

/// The monitor's picture right now with ordinary colours: width, height, RGBA. Blocks for a moment.
pub fn still(monitor: isize) -> Result<(u32, u32, Vec<u8>), String> {
    let text = |e: windows::core::Error| e.message();
    let white = screen(monitor).ok_or("not an HDR screen")?.white;
    let d = D3D11Context::new(crate::engine_impl::card_of(monitor).unwrap_or(-1)).map_err(text)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut capture = WgcCapture::new(CaptureTarget::Monitor(monitor), true);
    let (card, shader) = (d.clone(), Shader::new(&d).map_err(text)?);
    let mut taken = false;
    let on_frame = move |from: &ID3D11Texture2D, _: i64| {
        if !std::mem::replace(&mut taken, true) {
            let _ = tx.try_send(ordinary(&card, &shader, from, white));
        }
    };
    capture.start(&d, true, 0, Box::new(on_frame), Box::new(|| {})).map_err(text)?;
    let picture = rx.recv_timeout(std::time::Duration::from_secs(1));
    capture.stop();
    picture.map_err(|_| "no picture came")?.map_err(text)
}
fn ordinary(
    d: &D3D11Context,
    shader: &Shader,
    from: &ID3D11Texture2D,
    white: f32,
) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    let (w, h) = shade::size_of_texture(from);
    let format = Light::Sdr.format();
    let made = shade::texture(d, &shade::description(w, h, format, D3D11_BIND_RENDER_TARGET))?;
    let area = [0., 0., w as f32, h as f32];
    shader.into_part(from, Light::of(from, white), &shade::view(d, &made, None)?, Light::Sdr, area)?;
    let desc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..shade::description(w, h, format, D3D11_BIND_FLAG(0))
    };
    let staging = shade::texture(d, &desc)?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    // SAFETY: `h` rows of `w` pixels, read before the unmapping.
    unsafe {
        d.context.CopyResource(&staging, &made);
        d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for y in 0..h as usize {
            let row = (mapped.pData as *const u8).add(y * mapped.RowPitch as usize);
            let row = std::slice::from_raw_parts(row, w as usize * 4);
            pixels.extend(row.as_chunks::<4>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b, 255]));
        }
        d.context.Unmap(&staging, 0);
    }
    Ok((w, h, pixels))
}

fn ask() -> windows::core::Result<Look> {
    let mut screens = Vec::new();
    // SAFETY: enumeration; every structure is filled by DXGI.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for i in 0.. {
            let Ok(card) = factory.EnumAdapters1(i) else { break };
            for j in 0.. {
                let Ok(output) = card.EnumOutputs(j) else { break };
                let Ok(d) = output.cast::<IDXGIOutput6>().and_then(|o| o.GetDesc1()) else { continue };
                if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                    continue;
                }
                let mastering = Hdr10 {
                    primaries: [d.RedPrimary, d.GreenPrimary, d.BluePrimary, d.WhitePoint],
                    darkest: d.MinLuminance,
                    brightest: d.MaxLuminance,
                    average: d.MaxFullFrameLuminance,
                };
                let white = white_of(&d.DeviceName).unwrap_or(USUAL_WHITE);
                screens.push((d.Monitor.0 as isize, Screen { white, mastering }));
            }
        }
        Ok(Look { factory, screens })
    }
}

/// The brightness of ordinary windows on the monitor with this name (`\\.\DISPLAY1`).
fn white_of(name: &[u16; 32]) -> Option<f32> {
    // SAFETY: the arrays are as long as the counts say, and each request carries its own size and type.
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok().ok()?;
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (p, m) = (path.as_mut_ptr(), mode.as_mut_ptr());
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p, &mut modes, m, None).ok().ok()?;
        let text = |t: &[u16]| t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())].to_vec();
        path.truncate(paths as usize);
        path.iter().find_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of_val(&source) as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 || text(&source.viewGdiDeviceName) != text(name) {
                return None;
            }
            let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            level.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of_val(&level) as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            // 1000 = 80 nits
            (DisplayConfigGetDeviceInfo(&mut level.header) == 0 && level.SDRWhiteLevel > 0)
                .then(|| level.SDRWhiteLevel as f32 * 80. / 1000.)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Reads only; whatever this PC has.
    #[test]
    fn looking_again_is_cheap() {
        let on = is_on();
        look(|all| println!("{all:?}"));
        let started = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(is_on(), on);
        }
        println!("100 looks: {:?}", started.elapsed());
        assert!(started.elapsed().as_millis() < 100);
        assert_eq!(screen(0), None);
    }
    /// A made-up HDR picture becomes an ordinary one.
    #[test]
    fn a_still_has_ordinary_colours() {
        let d = D3D11Context::new(-1).unwrap();
        let desc = shade::description(33, 20, shade::HDR_FORMAT, D3D11_BIND_SHADER_RESOURCE);
        let from = shade::texture(&d, &desc).unwrap();
        // red of 80 nits
        let px = vec![[0x3c00u16, 0, 0, 0x3c00]; 33 * 20];
        unsafe { d.context.UpdateSubresource(&from, 0, None, px.as_ptr().cast(), 33 * 8, 0) };
        let (w, h, pixels) = ordinary(&d, &Shader::new(&d).unwrap(), &from, 160.).unwrap();
        assert_eq!((w, h, pixels.len()), (33, 20, 33 * 20 * 4));
        // half of the light of white is 188 of sRGB
        assert!(pixels.as_chunks::<4>().0.iter().all(|&[r, g, b, a]| (187..=189).contains(&r) && (g, b, a) == (0, 0, 255)));
    }
    #[test]
    fn the_brightness_of_ordinary_windows_is_known() {
        for output in lag_core::hardware::get_dxgi_outputs().iter().filter(|o| o.attached_to_desktop) {
            let mut name = [0; 32];
            output.device_name.encode_utf16().enumerate().for_each(|(i, c)| name[i] = c);
            let white = white_of(&name);
            println!("{}: {white:?}", output.device_name);
            assert!(white.is_none_or(|w| (80. ..=1000.).contains(&w)));
        }
    }
}
