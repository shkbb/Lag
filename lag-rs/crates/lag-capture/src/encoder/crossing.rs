//! Pictures from the card that captures to another card, which encodes them.
//!
//! Both ways of `ways.rs` go through memory both cards can reach. Should the bus get too busy later, `Crossing` goes
//! over to the smaller pictures.

use super::os::Maker;
use super::ways::{pick, remember, Case, Traffic, Trial, Way, TRIAL, TRIAL_TIME};
use super::Picture;
use crate::d3d::D3D11Context;
use crate::shade::description;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

/// Pictures on the way at once.
const SLOTS: usize = 4;
type Result<T> = std::result::Result<T, String>;
fn text(e: windows::core::Error) -> String {
    e.message()
}

struct Slot {
    /// On the capturing card, for reading.
    out: ID3D11Texture2D,
    /// On the encoding card, for writing.
    back: ID3D11Texture2D,
    pts_us: Option<i64>,
}
/// Textures of one size and format on their way through memory.
struct Lane {
    from: ID3D11DeviceContext,
    to: ID3D11DeviceContext,
    slots: Vec<Slot>,
    next: usize,
    rows: usize,
}
impl Lane {
    fn new(from: &D3D11Context, to: &D3D11Context, (w, h): (u32, u32), format: DXGI_FORMAT) -> Result<Self> {
        let staging = |card: &D3D11Context, access: D3D11_CPU_ACCESS_FLAG| {
            let desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: access.0 as u32,
                ..description(w, h, format, D3D11_BIND_FLAG(0))
            };
            crate::shade::texture(card, &desc).map_err(text)
        };
        let mut slots = Vec::new();
        for _ in 0..SLOTS {
            let (out, back) = (staging(from, D3D11_CPU_ACCESS_READ)?, staging(to, D3D11_CPU_ACCESS_WRITE)?);
            slots.push(Slot { out, back, pts_us: None });
        }
        let planes = format == DXGI_FORMAT_NV12 || format == DXGI_FORMAT_P010;
        let rows = if planes { h as usize * 3 / 2 } else { h as usize };
        Ok(Self { from: from.context.clone(), to: to.context.clone(), slots, next: 0, rows })
    }
    fn has_room(&self) -> bool {
        self.slots[self.next].pts_us.is_none()
    }
    fn is_empty(&self) -> bool {
        self.slots.iter().all(|s| s.pts_us.is_none())
    }
    fn send(&mut self, picture: &ID3D11Texture2D, pts_us: i64) {
        let slot = &mut self.slots[self.next];
        // SAFETY: same size and format on both sides; Flush hands the copy to the card now.
        unsafe {
            self.from.CopyResource(&slot.out, picture);
            self.from.Flush();
        }
        slot.pts_us = Some(pts_us);
        self.next = (self.next + 1) % SLOTS;
    }
    /// The oldest picture on the way, now on the other card, and its time. None: nothing has arrived (with `wait`:
    /// nothing is on the way).
    fn arrived(&mut self, wait: bool) -> Result<Option<(&ID3D11Texture2D, i64)>> {
        let oldest = (0..SLOTS).map(|i| (self.next + i) % SLOTS).find(|&i| self.slots[i].pts_us.is_some());
        let Some(slot) = oldest.map(|i| &mut self.slots[i]) else { return Ok(None) };
        let (mut src, mut dst) = (D3D11_MAPPED_SUBRESOURCE::default(), D3D11_MAPPED_SUBRESOURCE::default());
        let flags = if wait { 0 } else { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 };
        // SAFETY: both mappings hold `rows` rows of their own pitch and end in this block.
        unsafe {
            match self.from.Map(&slot.out, 0, D3D11_MAP_READ, flags, Some(&mut src)) {
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
                other => {
                    let pts = slot.pts_us.take();
                    other.map_err(text)?;
                    slot.pts_us = pts;
                }
            }
            let mapped = self.to.Map(&slot.back, 0, D3D11_MAP_WRITE, 0, Some(&mut dst));
            if mapped.is_ok() {
                let (from, to) = (src.RowPitch as usize, dst.RowPitch as usize);
                let (read, write) = (src.pData as *const u8, dst.pData as *mut u8);
                if from == to {
                    std::ptr::copy_nonoverlapping(read, write, from * self.rows);
                } else {
                    for y in 0..self.rows {
                        std::ptr::copy_nonoverlapping(read.add(y * from), write.add(y * to), from.min(to));
                    }
                }
                self.to.Unmap(&slot.back, 0);
            }
            self.from.Unmap(&slot.out, 0);
            let pts = slot.pts_us.take().expect("a picture on the way");
            mapped.map_err(text)?;
            Ok(Some((&slot.back, pts)))
        }
    }
}

/// The two cards and what is made of the pictures.
#[derive(Clone)]
pub struct Route {
    pub from: D3D11Context,
    pub to: D3D11Context,
    /// The clip.
    pub size: (u32, u32),
    pub picture: Picture,
    pub fps: i32,
}
/// Size and format of the captured pictures.
type Source = (u32, u32, DXGI_FORMAT);
fn source_of(desc: &D3D11_TEXTURE2D_DESC) -> Source {
    (desc.Width, desc.Height, desc.Format)
}
struct Road {
    way: Way,
    source: Source,
    lane: Lane,
    maker: Maker,
    /// The whole picture that arrived, where a shader can read it.
    there: Option<ID3D11Texture2D>,
}
impl Road {
    fn new(route: &Route, way: Way, source: &D3D11_TEXTURE2D_DESC) -> Result<Self> {
        let size = (source.Width, source.Height);
        let converts = if way == Way::Whole { &route.to } else { &route.from };
        let maker = Maker::new(converts, route.size, route.picture);
        let (crossing, format) = match way {
            Way::Whole => (size, source.Format),
            Way::Converted if route.picture.hdr.is_some() => (route.size, DXGI_FORMAT_P010),
            Way::Converted => (route.size, DXGI_FORMAT_NV12),
        };
        let lane = Lane::new(&route.from, &route.to, crossing, format)?;
        let there = if way == Way::Whole {
            let desc = description(size.0, size.1, source.Format, D3D11_BIND_SHADER_RESOURCE);
            Some(crate::shade::texture(&route.to, &desc).map_err(text)?)
        } else {
            None
        };
        Ok(Self { way, source: source_of(source), lane, maker, there })
    }
    fn send(&mut self, picture: &ID3D11Texture2D, pts_us: i64) -> Result<()> {
        if self.way == Way::Whole {
            self.lane.send(picture, pts_us);
        } else {
            self.lane.send(self.maker.make(picture)?, pts_us);
        }
        Ok(())
    }
    /// The next finished picture on the encoding card.
    fn arrived(&mut self, wait: bool) -> Result<Option<(&ID3D11Texture2D, i64)>> {
        let to = self.lane.to.clone();
        let Some((picture, pts)) = self.lane.arrived(wait)? else { return Ok(None) };
        if self.way == Way::Converted {
            return Ok(Some((picture, pts)));
        }
        let picture = match &self.there {
            Some(there) => {
                // SAFETY: same size and format.
                unsafe { to.CopyResource(there, picture) };
                there
            }
            None => picture,
        };
        Ok(Some((self.maker.make(picture)?, pts)))
    }
}

/// Time stamps of the capturing card around one picture.
struct Watch {
    span: ID3D11Query,
    begin: ID3D11Query,
    end: ID3D11Query,
}
impl Watch {
    fn new(card: &D3D11Context) -> Result<Self> {
        let query = |kind| {
            let mut made = None;
            let desc = D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 };
            // SAFETY: plain creation, checked.
            unsafe { card.device.CreateQuery(&desc, Some(&mut made)) }.map_err(text)?;
            made.ok_or_else(|| "no query".to_string())
        };
        Ok(Self {
            span: query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
            begin: query(D3D11_QUERY_TIMESTAMP)?,
            end: query(D3D11_QUERY_TIMESTAMP)?,
        })
    }
    /// Milliseconds; None when the card's clock was not steady or gave no answer in time.
    fn read(&self, c: &ID3D11DeviceContext) -> Option<f64> {
        fn get<T: Default>(c: &ID3D11DeviceContext, q: &ID3D11Query, until: Instant) -> Option<T> {
            let mut value = T::default();
            // `GetData` succeeds with S_FALSE while the answer is not there yet, so a mark tells the two apart.
            loop {
                let size = std::mem::size_of::<T>() as u32;
                let hr = unsafe {
                    (windows::core::Interface::vtable(c).GetData)(
                        windows::core::Interface::as_raw(c),
                        windows::core::Interface::as_raw(q),
                        (&mut value as *mut T).cast(),
                        size,
                        0,
                    )
                };
                match hr.0 {
                    0 => return Some(value),
                    1 if Instant::now() < until => std::thread::yield_now(),
                    _ => return None,
                }
            }
        }
        let until = Instant::now() + Duration::from_millis(50);
        let span: D3D11_QUERY_DATA_TIMESTAMP_DISJOINT = get(c, &self.span, until)?;
        let (begin, end): (u64, u64) = (get(c, &self.begin, until)?, get(c, &self.end, until)?);
        (!span.Disjoint.as_bool() && span.Frequency > 0)
            .then(|| end.saturating_sub(begin) as f64 * 1000. / span.Frequency as f64)
    }
}

fn try_way(route: &Route, way: Way, picture: &ID3D11Texture2D, desc: &D3D11_TEXTURE2D_DESC) -> Result<Trial> {
    let mut road = Road::new(route, way, desc)?;
    let c = &route.from.context;
    let mut watches = Vec::new();
    let mut arrivals = Vec::new();
    let started = Instant::now();
    for i in 0..TRIAL {
        if !road.lane.has_room() {
            road.arrived(true)?;
            arrivals.push(Instant::now());
        }
        let watch = Watch::new(&route.from)?;
        // SAFETY: the queries live in `watches` until they are read.
        unsafe {
            c.Begin(&watch.span);
            c.End(&watch.begin);
        }
        road.send(picture, i as i64)?;
        unsafe {
            c.End(&watch.end);
            c.End(&watch.span);
            c.Flush();
        }
        watches.push(watch);
        if started.elapsed() > TRIAL_TIME && arrivals.len() > 2 {
            break;
        }
    }
    while road.arrived(true)?.is_some() {
        arrivals.push(Instant::now());
    }
    let (first, last) = (arrivals[0], arrivals[arrivals.len() - 1]);
    let period = (last - first).as_secs_f64() * 1000. / (arrivals.len() - 1).max(1) as f64;
    let mut costs: Vec<f64> = watches.iter().filter_map(|w| w.read(c)).collect();
    costs.sort_by(f64::total_cmp);
    // without a clock the way's own time stands in for it
    let cost = costs.get(costs.len() / 2).copied().unwrap_or(period);
    Ok(Trial { period, cost })
}

fn describe(picture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: writes the description.
    unsafe { picture.GetDesc(&mut desc) };
    desc
}

pub struct Crossing {
    route: Route,
    road: Option<Road>,
    traffic: Traffic,
}
impl Crossing {
    pub fn new(route: Route) -> Self {
        Self { route, road: None, traffic: Traffic::default() }
    }
    pub fn way(&self) -> Option<Way> {
        self.road.as_ref().map(|r| r.way)
    }
    fn case(&self, desc: &D3D11_TEXTURE2D_DESC) -> Case {
        let r = &self.route;
        let format = desc.Format.0 as u32 * 2 + u32::from(r.picture.hdr.is_some());
        let names = (r.from.adapter_name.clone(), r.to.adapter_name.clone());
        (names.0, names.1, (desc.Width, desc.Height), r.size, format, r.fps)
    }

    /// Whether `send` can take this picture now. If not, one has to be taken out first (`arrived` with `wait`): the
    /// way is full, or the picture needs a new one while there still are pictures on the old.
    pub fn has_room(&mut self, picture: &ID3D11Texture2D) -> bool {
        let same = self.is_same(&describe(picture));
        let Some(road) = &self.road else { return true };
        if !same {
            return road.lane.is_empty();
        }
        let room = road.lane.has_room();
        if !room {
            self.traffic.waited();
        }
        room
    }
    /// Sends a picture on its way. There must be room.
    pub fn send(&mut self, picture: &ID3D11Texture2D, pts_us: i64) -> Result<()> {
        let desc = describe(picture);
        if !self.is_same(&desc) {
            self.road = None;
            let way = pick(self.case(&desc), |way| try_way(&self.route, way, picture, &desc));
            self.road = Some(Road::new(&self.route, way, &desc)?);
            self.traffic = Traffic::default();
        }
        let crowded = self.traffic.sent();
        let case = self.case(&desc);
        let road = self.road.as_mut().expect("a road");
        road.send(picture, pts_us)?;
        if crowded && road.way == Way::Whole {
            log::info!("[Crossing] the bus got busy: converted frames from here on.");
            remember(case, Way::Converted);
            road.source = Default::default(); // the next picture finds no road of its size and builds the other one
        }
        Ok(())
    }
    fn is_same(&self, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        self.road.as_ref().is_some_and(|r| r.source == source_of(desc))
    }
    /// The next finished picture on the encoding card, and its time.
    pub fn arrived(&mut self, wait: bool) -> Result<Option<(&ID3D11Texture2D, i64)>> {
        self.road.as_mut().map_or(Ok(None), |r| r.arrived(wait))
    }
}
