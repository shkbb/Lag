//! What it costs to record on one graphics card and encode on another, measured with made-up frames (no screen is
//! captured, no window is opened): `card_bench <capturing card> <encoding card> <width> <height> <fps> <seconds>`.
//! "whole": the screen's frames go over as they are (BGRA) and the other card converts them.
//! "converted": the capturing card converts, NV12 goes over.
//! Last, the way Lag itself goes: it tries both and encodes on the other card.
#[cfg(windows)]
struct Print;
#[cfg(windows)]
impl log::Log for Print {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        if r.args().to_string().starts_with("[Crossing]") {
            println!("{}", r.args());
        }
    }
    fn flush(&self) {}
}
#[cfg(windows)]
fn main() {
    use lag_capture::{convert::Bgra2Nv12Converter, d3d::D3D11Context, shade};
    use std::time::{Duration, Instant};
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};
    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
    }
    // as Lag does
    unsafe { timeBeginPeriod(1) };
    let a: Vec<i32> = std::env::args().skip(1).map(|a| a.parse().expect("a number")).collect();
    let [from, to, w, h, fps, seconds] = a[..] else { panic!("capturing encoding width height fps seconds") };
    let (w, h) = (w as u32, h as u32);
    let (from, to) = (D3D11Context::new(from).unwrap(), D3D11Context::new(to).unwrap());
    println!("{} -> {}, {w}x{h} at {fps}", from.adapter_name, to.adapter_name);
    let pixels: Vec<Vec<u32>> = (0..3u32)
        .map(|i| {
            // like a game: soft colours, a texture, edges that move; not noise, which no encoder keeps up with
            let px: Vec<u32> = (0..w * h)
                .map(|p| {
                    let (x, y) = (p % w + i * 6, p / w);
                    let grain = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) >> 29;
                    let block = if (x / 90 + y / 70) % 5 == 0 { 40 } else { 0 };
                    let part = |v: u32| (v + block + grain).min(255);
                    0xff00_0000 | part(x * 160 / w) << 16 | part(y * 160 / h) << 8 | part((x + y) / 24 % 120)
                })
                .collect();
            px
        })
        .collect();
    let frames: Vec<_> = pixels
        .iter()
        .map(|px| {
            let desc = shade::description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE);
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
            let mut t = None;
            unsafe { from.device.CreateTexture2D(&desc, Some(&init), Some(&mut t)).unwrap() };
            t.unwrap()
        })
        .collect();
    let staging = |d: &D3D11Context, format, write: bool| {
        let access = if write { D3D11_CPU_ACCESS_WRITE } else { D3D11_CPU_ACCESS_READ };
        let usage = D3D11_USAGE_STAGING;
        let desc = shade::description(w, h, format, D3D11_BIND_FLAG(0));
        shade::texture(d, &D3D11_TEXTURE2D_DESC { Usage: usage, CPUAccessFlags: access.0 as u32, ..desc }).unwrap()
    };
    let query = |d: &D3D11Context, kind| {
        let mut q = None;
        unsafe { d.device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut q)).unwrap() };
        q.unwrap()
    };
    for whole in [true, false] {
        let format = if whole { DXGI_FORMAT_B8G8R8A8_UNORM } else { DXGI_FORMAT_NV12 };
        let (out, back) = (
            (0..4).map(|_| staging(&from, format, false)).collect::<Vec<_>>(),
            (0..4).map(|_| staging(&to, format, true)).collect::<Vec<_>>(),
        );
        let bind = if whole { D3D11_BIND_SHADER_RESOURCE } else { D3D11_BIND_FLAG(0) };
        let there = shade::texture(&to, &shade::description(w, h, format, bind)).unwrap();
        let mut first = Bgra2Nv12Converter::new(&from, w, h).unwrap();
        let mut second = Bgra2Nv12Converter::new(&to, w, h).unwrap();
        let clock = |d| {
            (0..4)
                .map(|_| {
                    (
                        query(d, D3D11_QUERY_TIMESTAMP_DISJOINT),
                        query(d, D3D11_QUERY_TIMESTAMP),
                        query(d, D3D11_QUERY_TIMESTAMP),
                    )
                })
                .collect::<Vec<_>>()
        };
        let (clocks, others) = (clock(&from), clock(&to));
        let read = |d: &D3D11Context, (all, begin, end): &(ID3D11Query, ID3D11Query, ID3D11Query)| unsafe {
            let mut span = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
            let (mut b, mut e) = (0u64, 0u64);
            let size = std::mem::size_of_val(&span) as u32;
            while d
                .context
                .GetData(all, Some((&mut span as *mut D3D11_QUERY_DATA_TIMESTAMP_DISJOINT).cast()), size, 0)
                .is_err()
                || span.Frequency == 0
            {
                std::thread::yield_now();
            }
            let _ = d.context.GetData(begin, Some((&mut b as *mut u64).cast()), 8, 0);
            let _ = d.context.GetData(end, Some((&mut e as *mut u64).cast()), 8, 0);
            e.saturating_sub(b) as f64 / span.Frequency as f64 * 1000.
        };
        let n = (fps * seconds) as usize;
        let (mut capturing, mut encoding, mut cpu, mut late) = (Vec::new(), Vec::new(), Vec::new(), 0);
        let started = Instant::now();
        for i in 0..n {
            let due = Duration::from_secs_f64(i as f64 / fps as f64);
            match due.checked_sub(started.elapsed()) {
                Some(rest) => std::thread::sleep(rest),
                None => late += 1,
            }
            let t = Instant::now();
            unsafe {
                let c = &from.context;
                let (all, begin, end) = &clocks[i % 4];
                c.Begin(all);
                c.End(begin);
                let picture = &frames[i % 3];
                let picture = if whole { picture } else { first.convert(picture).unwrap() };
                c.CopyResource(&out[i % 4], picture);
                c.End(end);
                c.End(all);
                c.Flush();
                cpu.push(t.elapsed());
                if i < 2 {
                    continue;
                }
                // the frame before the last one
                let k = (i - 2) % 4;
                let t = Instant::now();
                let (mut src, mut dst) = (D3D11_MAPPED_SUBRESOURCE::default(), D3D11_MAPPED_SUBRESOURCE::default());
                c.Map(&out[k], 0, D3D11_MAP_READ, 0, Some(&mut src)).unwrap();
                to.context.Map(&back[k], 0, D3D11_MAP_WRITE, 0, Some(&mut dst)).unwrap();
                let rows = if whole { h } else { h * 3 / 2 };
                let bytes = if whole { w * 4 } else { w };
                for y in 0..rows as usize {
                    std::ptr::copy_nonoverlapping(
                        (src.pData as *const u8).add(y * src.RowPitch as usize),
                        (dst.pData as *mut u8).add(y * dst.RowPitch as usize),
                        bytes as usize,
                    );
                }
                c.Unmap(&out[k], 0);
                let c = &to.context;
                c.Unmap(&back[k], 0);
                let (all, begin, end) = &others[k];
                c.Begin(all);
                c.End(begin);
                c.CopyResource(&there, &back[k]);
                if whole {
                    second.convert(&there).unwrap();
                }
                c.End(end);
                c.End(all);
                c.Flush();
                let last = cpu.len() - 1;
                cpu[last] += t.elapsed();
                capturing.push(read(&from, &clocks[k]));
                encoding.push(read(&to, &others[k]));
            }
        }
        let middle = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            (v[v.len() / 2], v[v.len() * 95 / 100])
        };
        let mut cpu: Vec<f64> = cpu.iter().map(|d| d.as_secs_f64() * 1000.).collect();
        let mb = w as f64 * h as f64 * if whole { 4. } else { 1.5 } / 1e6;
        let ((a, a95), (b, b95), (c, c95)) = (middle(&mut capturing), middle(&mut encoding), middle(&mut cpu));
        println!(
            "{:<10} {mb:5.1} MB a frame, {:4.0} MB/s | capturing card {a:.2} (95%: {a95:.2}) ms | encoding card {b:.2} ({b95:.2}) ms | processor {c:.2} ({c95:.2}) ms | {:.0} fps, late {late}",
            if whole { "whole" } else { "converted" },
            mb * fps as f64,
            n as f64 / started.elapsed().as_secs_f64()
        );
    }

    use lag_capture::encoder;
    let _ = log::set_logger(&Print).map(|()| log::set_max_level(log::LevelFilter::Info));
    let device = from.with_coder(to);
    let choice = encoder::select_for_adapter(encoder::available(), None, device.coder().vendor_id).unwrap();
    let mut lag =
        encoder::VideoEncoder::new(&device, choice, w as i32, h as i32, 0, 4, fps, Default::default()).unwrap();
    let n = i64::from(fps * seconds);
    let (mut packets, mut slow, mut busy) = (0, 0, Vec::new());
    lag.encode(&frames[0], 0).unwrap(); // tries the ways out
    packets += lag.pump(true).len();
    let started = Instant::now();
    for i in 1..n {
        let due = Duration::from_secs_f64(i as f64 / fps as f64);
        match due.checked_sub(started.elapsed()) {
            Some(rest) => std::thread::sleep(rest),
            None => slow += 1,
        }
        let t = Instant::now();
        packets += lag.encode(&frames[i as usize % 3], i * 1_000_000 / i64::from(fps)).unwrap().len();
        busy.push(t.elapsed().as_secs_f64() * 1000.);
    }
    let took = started.elapsed().as_secs_f64();
    let (making, coding, all) = (lag.timings.convert_us, lag.timings.encode_us, lag.timings.frames);
    println!("of that: making the pictures {} us, the encoder {} us a frame", making / all, coding / all);
    packets += lag.flush().len();
    busy.sort_by(f64::total_cmp);
    println!(
        "Lag: {packets} of {n} frames encoded, {:.0} fps, late {slow}; the capture thread is busy {:.2} ms a frame (95%: {:.2})",
        (n - 1) as f64 / took,
        busy[busy.len() / 2],
        busy[busy.len() * 95 / 100]
    );
    // the encoder alone: the same frames, made on its own card
    let own = device.coder().clone();
    let choice = encoder::select_for_adapter(encoder::available(), None, own.vendor_id).unwrap();
    let name = choice.friendly_name;
    let mut alone =
        encoder::VideoEncoder::new(&own, choice, w as i32, h as i32, 0, 4, fps, Default::default()).unwrap();
    let blank = shade::description(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE);
    let there: Vec<_> = pixels
        .iter()
        .map(|px| {
            let t = shade::texture(&own, &blank).unwrap();
            unsafe { own.context.UpdateSubresource(&t, 0, None, px.as_ptr().cast(), w * 4, 0) };
            t
        })
        .collect();
    let started = Instant::now();
    for i in 0..n {
        alone.encode(&there[i as usize % 3], i * 1_000_000 / i64::from(fps)).unwrap();
        if started.elapsed().as_secs() >= 3 {
            break;
        }
    }
    alone.flush();
    println!(
        "The encoder alone ({name}): {:.0} fps at most",
        alone.timings.frames as f64 / started.elapsed().as_secs_f64()
    );
}
#[cfg(not(windows))]
fn main() {}
