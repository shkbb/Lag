//! What one frame's way from the screen's picture to the encoder's costs the graphics card, on made-up frames (no
//! screen is captured, no window is opened): `convert_bench <card> <width> <height> <out width> <out height> <frames>`.
//! The ways take turns, frame by frame, so that the card's clock is the same for all of them.
#[cfg(windows)]
fn main() {
    use lag_capture::{
        convert::Bgra2Nv12Converter,
        d3d::D3D11Context,
        shade::{self, Planes, Shader},
    };
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};
    let a: Vec<i32> = std::env::args().skip(1).map(|a| a.parse().expect("a number")).collect();
    let [card, w, h, ow, oh, frames] = a[..] else { panic!("card width height out-width out-height frames") };
    let (w, h, ow, oh) = (w as u32, h as u32, ow as u32, oh as u32);
    let d = D3D11Context::new(card).unwrap();
    let px: Vec<u32> = (0..w * h)
        .map(|p| 0xff00_0000 | (p % w * 255 / w) << 16 | (p / w * 255 / h) << 8 | (p.wrapping_mul(2_654_435_761) >> 28))
        .collect();
    let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    let desc = shade::description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, bind);
    let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut from = None;
    unsafe { d.device.CreateTexture2D(&desc, Some(&init), Some(&mut from)).unwrap() };
    let from = from.unwrap();
    let copy = shade::texture(&d, &desc).unwrap();
    let mut video = Bgra2Nv12Converter::new(&d, ow, oh).unwrap();
    let (shader, planes) = (Shader::new(&d).unwrap(), Planes::new(&d, ow, oh, false).unwrap());
    let query = |kind| {
        let mut q = None;
        unsafe { d.device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut q)).unwrap() };
        q.unwrap()
    };
    let all = query(D3D11_QUERY_TIMESTAMP_DISJOINT);
    let (begin, end) = (query(D3D11_QUERY_TIMESTAMP), query(D3D11_QUERY_TIMESTAMP));
    let area = [0., 0., ow as f32, oh as f32];
    let mut times = [const { Vec::new() }; 3];
    for i in 0..frames as usize * 3 {
        let c = &d.context;
        unsafe {
            c.Begin(&all);
            c.End(&begin);
            match i % 3 {
                0 => c.CopyResource(&copy, &from),
                1 => _ = video.convert(&from).unwrap(),
                _ => shader.onto_planes(&from, 0., &planes, area, false).unwrap(),
            }
            c.End(&end);
            c.End(&all);
            c.Flush();
            let mut span = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
            let (mut b, mut e) = (0u64, 0u64);
            let size = std::mem::size_of_val(&span) as u32;
            while span.Frequency == 0 {
                let _ = c.GetData(&all, Some((&mut span as *mut D3D11_QUERY_DATA_TIMESTAMP_DISJOINT).cast()), size, 0);
            }
            while b == 0 {
                let _ = c.GetData(&begin, Some((&mut b as *mut u64).cast()), 8, 0);
            }
            while e == 0 {
                let _ = c.GetData(&end, Some((&mut e as *mut u64).cast()), 8, 0);
            }
            if !span.Disjoint.as_bool() {
                times[i % 3].push(e.saturating_sub(b) as f64 / span.Frequency as f64 * 1e6);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    println!("{}, {w}x{h} -> {ow}x{oh}, microseconds of the card a frame", d.adapter_name);
    for (name, mut t) in ["a copy", "copy + video processor", "shader"].into_iter().zip(times) {
        t.sort_by(f64::total_cmp);
        println!("{name:<24} middle {:6.0}   95%: {:6.0}", t[t.len() / 2], t[t.len() * 95 / 100]);
    }
}
#[cfg(not(windows))]
fn main() {}
