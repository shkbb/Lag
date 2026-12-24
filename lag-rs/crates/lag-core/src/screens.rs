//! Several screens in one video: which place of the picture each of them gets. The recorder draws by it and the
//! settings show it, so what the editor shows is what the video becomes.
use serde::{Deserialize, Serialize};

/// A screen as it stands on the desk, in pixels.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Screen {
    /// `MonitorInfo::stable_id`, or whatever else tells it from the others.
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}
impl Screen {
    fn aspect(&self) -> f64 {
        self.width.max(1) as f64 / self.height.max(1) as f64
    }
}

/// How the screens are laid out.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// As the monitors stand on the desk.
    #[default]
    Desk,
    /// One beside the other, all of the same height.
    Row,
    Grid,
    /// The main screen fills the picture, the others are small in its corner.
    Inset,
    /// Where the user put them.
    Custom,
}
impl Layout {
    pub const ALL: [Layout; 5] = [Self::Desk, Self::Row, Self::Grid, Self::Inset, Self::Custom];
    /// As it stands in settings.json.
    pub fn key(self) -> &'static str {
        match self {
            Self::Desk => "desk",
            Self::Row => "row",
            Self::Grid => "grid",
            Self::Inset => "inset",
            Self::Custom => "custom",
        }
    }
    /// The i18n key of its name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Desk => "Layout_Desk",
            Self::Row => "Layout_Row",
            Self::Grid => "Layout_Grid",
            Self::Inset => "Layout_Inset",
            Self::Custom => "Layout_Custom",
        }
    }
    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|l| l.key() == key).unwrap_or_default()
    }
}

/// The user's own place for a screen: fractions of the picture.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Place {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What the user chose; `arrange` makes the picture out of it and of the screens there are.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Choice {
    pub layout: Layout,
    /// For `Layout::Custom`, the lowest one first.
    pub places: Vec<Place>,
    /// Width by height of the whole picture for `Layout::Custom`; 0 = as on the desk.
    pub aspect: f64,
    /// Screens that are left out (their ids).
    pub left_out: Vec<String>,
}

/// A screen in the picture: which one of the given, and its area in pixels (left, top, width, height).
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub screen: usize,
    pub area: [u32; 4],
}
/// The picture; the parts are drawn in their order, a later one covers the earlier.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub parts: Vec<Part>,
}

/// The longest side any encoder takes (HEVC and AV1).
const LONGEST: f64 = 8192.;
/// The smallest side of a place, as a fraction of the picture.
pub const SMALLEST: f64 = 0.05;
/// A small screen's width in `Layout::Inset`, and its distance from the edge and from the next one.
const INSET: f64 = 0.24;
const MARGIN: f64 = 0.015;

/// Fractions of the picture: a screen and its left, top, width, height.
type Placed = (usize, [f64; 4]);

/// The picture for these screens. None: no screen is left to record.
pub fn arrange(screens: &[Screen], choice: &Choice) -> Option<Picture> {
    let kept: Vec<usize> = (0..screens.len())
        .filter(|&i| screens[i].width > 1 && screens[i].height > 1 && !choice.left_out.contains(&screens[i].id))
        .collect();
    if kept.is_empty() {
        return None;
    }
    let (aspect, placed) = match choice.layout {
        Layout::Desk => desk(screens, &kept),
        Layout::Row => row(screens, &kept),
        Layout::Grid => grid(screens, &kept),
        Layout::Inset => inset(screens, &kept),
        Layout::Custom => custom(screens, &kept, choice),
    };
    Some(full_size(screens, aspect, &placed))
}
fn in_order(screens: &[Screen], kept: &[usize]) -> Vec<usize> {
    let mut order = kept.to_vec();
    order.sort_by_key(|&i| (screens[i].x, screens[i].y));
    order
}
fn desk(screens: &[Screen], kept: &[usize]) -> (f64, Vec<Placed>) {
    let edges = |i: usize| {
        let s = &screens[i];
        let (x, y) = (i64::from(s.x), i64::from(s.y));
        [x, y, x + i64::from(s.width), y + i64::from(s.height)]
    };
    let overlap = |a: [i64; 4], b: [i64; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    // one shown twice, or a system that does not tell where they stand
    let unknown = kept.iter().enumerate().any(|(n, &i)| kept[n + 1..].iter().any(|&j| overlap(edges(i), edges(j))));
    if unknown {
        return row(screens, kept);
    }
    let all: Vec<_> = kept.iter().map(|&i| edges(i)).collect();
    let (left, top) = (all.iter().map(|e| e[0]).min().unwrap_or(0), all.iter().map(|e| e[1]).min().unwrap_or(0));
    let (right, bottom) = (all.iter().map(|e| e[2]).max().unwrap_or(1), all.iter().map(|e| e[3]).max().unwrap_or(1));
    let (w, h) = ((right - left) as f64, (bottom - top) as f64);
    let placed = kept.iter().zip(&all).map(|(&i, e)| {
        (i, [(e[0] - left) as f64 / w, (e[1] - top) as f64 / h, (e[2] - e[0]) as f64 / w, (e[3] - e[1]) as f64 / h])
    });
    (w / h, placed.collect())
}
fn row(screens: &[Screen], kept: &[usize]) -> (f64, Vec<Placed>) {
    let order = in_order(screens, kept);
    let whole: f64 = order.iter().map(|&i| screens[i].aspect()).sum();
    let mut x = 0.;
    let placed = order.into_iter().map(|i| {
        let width = screens[i].aspect() / whole;
        x += width;
        (i, [x - width, 0., width, 1.])
    });
    (whole, placed.collect())
}
fn grid(screens: &[Screen], kept: &[usize]) -> (f64, Vec<Placed>) {
    let order = in_order(screens, kept);
    let across = (order.len() as f64).sqrt().ceil() as usize;
    let down = order.len().div_ceil(across);
    let cell = screens[largest(screens, kept)].aspect();
    let (w, h) = (1. / across as f64, 1. / down as f64);
    let placed = order.iter().enumerate().map(|(n, &i)| {
        let (column, line) = (n % across, n / across);
        // the last line may be shorter: it stands in the middle
        let missing = across - (order.len() - line * across).min(across);
        let x = (column as f64 + missing as f64 / 2.) * w;
        (i, inside([x, line as f64 * h, w, h], cell, screens[i].aspect()))
    });
    (cell * across as f64 / down as f64, placed.collect())
}
/// The largest part of a cell (`cell`: its width by height in pixels) that has the screen's shape, in its middle.
fn inside([x, y, w, h]: [f64; 4], cell: f64, screen: f64) -> [f64; 4] {
    let (iw, ih) = if screen > cell { (w, h * cell / screen) } else { (w * screen / cell, h) };
    [x + (w - iw) / 2., y + (h - ih) / 2., iw, ih]
}
fn largest(screens: &[Screen], kept: &[usize]) -> usize {
    let area = |i: usize| u64::from(screens[i].width) * u64::from(screens[i].height);
    kept.iter().copied().max_by_key(|&i| (area(i), std::cmp::Reverse(i))).unwrap_or(0)
}
fn inset(screens: &[Screen], kept: &[usize]) -> (f64, Vec<Placed>) {
    let main = kept.iter().copied().find(|&i| screens[i].is_primary).unwrap_or_else(|| largest(screens, kept));
    let aspect = screens[main].aspect();
    let mut placed = vec![(main, [0., 0., 1., 1.])];
    let (gap_x, gap_y) = (MARGIN, MARGIN * aspect);
    // a column from the bottom right corner up, the next one to its left
    let (mut right, mut bottom, mut widest) = (1. - gap_x, 1. - gap_y, 0f64);
    for i in in_order(screens, kept).into_iter().filter(|&i| i != main) {
        let (mut w, mut h) = (INSET, INSET * aspect / screens[i].aspect());
        if h > 0.45 {
            (w, h) = (w * 0.45 / h, 0.45);
        }
        if bottom - h < gap_y {
            (right, bottom, widest) = (right - widest - gap_x, 1. - gap_y, 0.);
        }
        placed.push((i, [(right - w).max(0.), bottom - h, w, h]));
        bottom -= h + gap_y;
        widest = widest.max(w);
    }
    (aspect, placed)
}
fn custom(screens: &[Screen], kept: &[usize], choice: &Choice) -> (f64, Vec<Placed>) {
    let mut free = kept.to_vec();
    let mut found: Vec<Option<usize>> = Vec::new();
    for place in &choice.places {
        let at = free.iter().position(|&i| screens[i].id == place.id);
        found.push(at.map(|at| free.remove(at)));
    }
    // other names for the same screens (Linux tells them by their order only)
    if found.iter().all(Option::is_none) {
        let mut order = in_order(screens, &free).into_iter();
        found = choice.places.iter().map(|_| order.next()).collect();
    }
    let place = |p: &Place| {
        let (w, h) = (p.width.clamp(SMALLEST, 1.), p.height.clamp(SMALLEST, 1.));
        [p.x.clamp(0., 1. - w), p.y.clamp(0., 1. - h), w, h]
    };
    let placed: Vec<_> = choice.places.iter().zip(found).filter_map(|(p, i)| Some((i?, place(p)))).collect();
    if placed.is_empty() {
        return desk(screens, kept);
    }
    let aspect = if (0.1..=20.).contains(&choice.aspect) { choice.aspect } else { desk(screens, kept).0 };
    (aspect, placed)
}
/// The place that takes the most of the picture keeps every pixel of its screen; the others follow.
fn full_size(screens: &[Screen], aspect: f64, placed: &[Placed]) -> Picture {
    let of = |(_, a): &&Placed| a[2] * a[3];
    let Some((i, a)) = placed.iter().max_by(|a, b| of(a).total_cmp(&of(b))) else { return Picture::default() };
    let by_width = screens[*i].width as f64 / a[2];
    let by_height = screens[*i].height as f64 / a[3] * aspect;
    let width = by_width.max(by_height).min(LONGEST).min(LONGEST * aspect);
    let even = |v: f64| ((v / 2.).round() as u32) * 2;
    let (width, height) = (even(width).max(2), even(width / aspect).max(2));
    let parts = placed.iter().map(|&(screen, [x, y, w, h])| {
        let (left, top) = (even(x * width as f64).min(width - 2), even(y * height as f64).min(height - 2));
        let (right, bottom) = (even((x + w) * width as f64).min(width), even((y + h) * height as f64).min(height));
        Part { screen, area: [left, top, right.max(left + 2) - left, bottom.max(top + 2) - top] }
    });
    Picture { width, height, parts: parts.collect() }
}
/// The picture as places of the user's own, to go on from in the editor.
pub fn places_of(picture: &Picture, screens: &[Screen]) -> Vec<Place> {
    let (w, h) = (picture.width.max(1) as f64, picture.height.max(1) as f64);
    let place = |p: &Part| {
        let [x, y, pw, ph] = p.area.map(f64::from);
        Place { id: screens[p.screen].id.clone(), x: x / w, y: y / h, width: pw / w, height: ph / h }
    };
    picture.parts.iter().map(place).collect()
}

/// The desktop's own units into pixels: with a scaled screen on the desk everything grows by its scale, so none loses
/// a pixel and all of them still touch.
pub fn in_pixels(screens: &mut [Screen], sizes: &[Option<(u32, u32)>]) {
    let described = screens.iter().all(|s| s.width > 0 && s.height > 0);
    let scale = |(s, size): (&Screen, &Option<(u32, u32)>)| size.map_or(0., |p| p.0 as f64 / s.width as f64);
    let most = if described { screens.iter().zip(sizes).map(scale).fold(1., f64::max) } else { 1. };
    for (s, size) in screens.iter_mut().zip(sizes) {
        let Some((width, height)) = *size else {
            // it shows nothing: it is not in the picture
            (s.width, s.height) = (0, 0);
            continue;
        };
        if !described {
            (s.x, s.y, s.width, s.height) = (0, 0, width, height);
            continue;
        }
        let at = |v: i32| (f64::from(v) * most).round() as i32;
        let (right, bottom) = (at(s.x + s.width as i32), at(s.y + s.height as i32));
        (s.x, s.y) = (at(s.x), at(s.y));
        (s.width, s.height) = ((right - s.x) as u32, (bottom - s.y) as u32);
    }
}
/// The video's size: `target_height` as in the settings, 0 = every pixel. `longest`: the longest side its codec takes.
pub fn video_size(picture: &Picture, target_height: i32, longest: u32) -> (u32, u32) {
    let (w, h) = match u32::try_from(target_height) {
        Ok(h) if h > 0 && h < picture.height => {
            (((picture.width as f64 * h as f64 / picture.height as f64 / 2.).round() as u32) * 2, h & !1)
        }
        _ => (picture.width, picture.height),
    };
    if w.max(h) <= longest {
        return (w, h);
    }
    let scale = longest as f64 / w.max(h) as f64;
    let fitted = |v: u32| (((v as f64 * scale) as u32) & !1).max(2);
    (fitted(w), fitted(h))
}

/// The edges that are held while a place is made larger or smaller; none = the whole place is moved.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}
/// An edge this near to another one, or to the picture's, goes to it (a fraction of the picture).
const NEAR: f64 = 0.012;
fn snapped(at: f64, to: &[f64]) -> Option<f64> {
    let nearest = to.iter().copied().min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))?;
    ((nearest - at).abs() <= NEAR).then_some(nearest)
}
/// The width of a place for its height, so that the screen keeps its shape in a picture of `aspect`.
fn shape(place: &Place, screens: &[Screen], aspect: f64) -> f64 {
    let own = screens.iter().find(|s| s.id == place.id).map_or(aspect * place.width / place.height, Screen::aspect);
    own / aspect
}
/// The place `i` after the mouse went `by` (fractions of the picture) from where it took it.
pub fn dragged(places: &[Place], i: usize, screens: &[Screen], aspect: f64, held: Edges, by: (f64, f64)) -> Place {
    let start = &places[i];
    let others = || places.iter().enumerate().filter(move |(k, _)| *k != i).map(|(_, p)| p);
    let xs: Vec<f64> = others().flat_map(|p| [p.x, p.x + p.width]).chain([0., 1.]).collect();
    let ys: Vec<f64> = others().flat_map(|p| [p.y, p.y + p.height]).chain([0., 1.]).collect();
    let mut place = start.clone();
    if held == Edges::default() {
        // whichever edge is nearer to something, or the middle to the picture's
        let along = |at: f64, size: f64, to: &[f64]| {
            let at = at.clamp(0., (1. - size).max(0.));
            let edges = [(at, 0.), (at + size, size)].into_iter().filter_map(|(e, off)| Some(snapped(e, to)? - off));
            let middle = snapped(at + size / 2., &[0.5]).map(|m| m - size / 2.);
            let best = edges.chain(middle).min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()));
            best.unwrap_or(at).clamp(0., (1. - size).max(0.))
        };
        place.x = along(start.x + by.0, start.width, &xs);
        place.y = along(start.y + by.1, start.height, &ys);
        return place;
    }
    let shape = shape(start, screens, aspect);
    let (right, bottom) = (start.x + start.width, start.y + start.height);
    // the wished size by each held edge, in heights
    let across = (held.left || held.right).then(|| {
        let edge = if held.left { start.x + by.0 } else { right + by.0 };
        let edge = snapped(edge, &xs).unwrap_or(edge);
        (if held.left { right - edge } else { edge - start.x }) / shape
    });
    let down = (held.top || held.bottom).then(|| {
        let edge = if held.top { start.y + by.1 } else { bottom + by.1 };
        let edge = snapped(edge, &ys).unwrap_or(edge);
        if held.top {
            bottom - edge
        } else {
            edge - start.y
        }
    });
    let height = match (across, down) {
        (Some(a), Some(d)) => a.max(d),
        (a, d) => a.or(d).unwrap_or(start.height),
    };
    // it stays in the picture, and the opposite edges stay where they are
    let room = (if held.left { right } else { 1. - start.x }) / shape;
    let height = height.min(room).min(if held.top { bottom } else { 1. - start.y });
    let height = height.max(SMALLEST.max(SMALLEST / shape)).min(1f64.min(1. / shape));
    (place.width, place.height) = (height * shape, height);
    place.x = (if held.left { right - place.width } else { start.x }).clamp(0., 1. - place.width);
    place.y = (if held.top { bottom - place.height } else { start.y }).clamp(0., 1. - place.height);
    place
}
/// As large as the picture allows, in its middle.
pub fn filling(place: &Place, screens: &[Screen], aspect: f64) -> Place {
    let [x, y, width, height] = inside([0., 0., 1., 1.], aspect, shape(place, screens, aspect) * aspect);
    Place { id: place.id.clone(), x, y, width, height }
}
/// A screen that has no place yet: small, in the bottom right corner.
pub fn small(screen: &Screen, aspect: f64) -> Place {
    let height = (INSET * aspect / screen.aspect()).min(0.45);
    let width = height * screen.aspect() / aspect;
    let (x, y) = (1. - MARGIN - width, 1. - MARGIN * aspect - height);
    Place { id: screen.id.clone(), x: x.max(0.), y: y.max(0.), width, height }
}
/// The same places in a picture of another shape: the old picture as a whole, as large as the new one takes it.
pub fn reshaped(places: &[Place], from: f64, to: f64) -> Vec<Place> {
    let [x, y, w, h] = inside([0., 0., 1., 1.], to, from);
    let moved = |p: &Place| Place {
        id: p.id.clone(),
        x: x + p.x * w,
        y: y + p.y * h,
        width: p.width * w,
        height: p.height * h,
    };
    places.iter().map(moved).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: &str, x: i32, y: i32, width: u32, height: u32, is_primary: bool) -> Screen {
        Screen { id: id.into(), x, y, width, height, is_primary }
    }
    fn three() -> Vec<Screen> {
        vec![
            screen("main", 0, 0, 2752, 1152, true),
            screen("right", 3440, 360, 1920, 1080, false),
            screen("left", -1920, 360, 1920, 1080, false),
        ]
    }
    fn of(layout: Layout) -> Choice {
        Choice { layout, ..Default::default() }
    }

    #[test]
    fn as_on_the_desk() {
        let p = arrange(&three(), &of(Layout::Desk)).unwrap();
        // 7280 x 1440, every pixel kept
        assert_eq!((p.width, p.height), (7280, 1440));
        assert_eq!(p.parts[0], Part { screen: 0, area: [1920, 0, 2752, 1152] });
        assert_eq!(p.parts[1], Part { screen: 1, area: [5360, 360, 1920, 1080] });
        assert_eq!(p.parts[2], Part { screen: 2, area: [0, 360, 1920, 1080] });
        // nobody tells where they stand: one beside the other
        let mut unknown = three();
        unknown.iter_mut().for_each(|s| (s.x, s.y) = (0, 0));
        assert_eq!(arrange(&unknown, &of(Layout::Desk)), arrange(&unknown, &of(Layout::Row)));
    }
    #[test]
    fn a_row_has_one_height_and_the_order_of_the_desk() {
        let p = arrange(&three(), &of(Layout::Row)).unwrap();
        assert_eq!(p.parts.iter().map(|p| p.screen).collect::<Vec<_>>(), [2, 0, 1]);
        assert!(p.parts.iter().all(|a| a.area[1] == 0 && a.area[3] == p.height));
        assert_eq!(p.height, 1152);
        assert_eq!(p.parts.iter().map(|a| a.area[2]).sum::<u32>(), p.width);
    }
    #[test]
    fn a_grid_keeps_the_shape_of_every_screen() {
        for n in 1..=7 {
            let screens: Vec<_> = (0..n).map(|i| screen(&i.to_string(), i * 2000, 0, 1920, 1080, i == 0)).collect();
            let p = arrange(&screens, &of(Layout::Grid)).unwrap();
            assert_eq!(p.parts.len(), n as usize);
            for (a, part) in p.parts.iter().enumerate() {
                let [x, y, w, h] = part.area;
                assert!((w as f64 / h as f64 / (16. / 9.) - 1.).abs() < 0.01, "{part:?}");
                assert!(x + w <= p.width && y + h <= p.height);
                for other in &p.parts[a + 1..] {
                    let [ox, oy, ow, oh] = other.area;
                    assert!(x + w <= ox || ox + ow <= x || y + h <= oy || oy + oh <= y, "{part:?} {other:?}");
                }
            }
        }
    }
    #[test]
    fn the_main_screen_fills_the_picture_behind_the_small_ones() {
        let p = arrange(&three(), &of(Layout::Inset)).unwrap();
        assert_eq!((p.width, p.height), (2752, 1152));
        assert_eq!(p.parts[0], Part { screen: 0, area: [0, 0, 2752, 1152] });
        for part in &p.parts[1..] {
            let [x, y, w, h] = part.area;
            assert!(x + w < p.width && y + h < p.height && w < 700, "{part:?}");
            assert!((w as f64 / h as f64 / (16. / 9.) - 1.).abs() < 0.01, "{part:?}");
        }
    }
    #[test]
    fn the_users_own_places() {
        let place = |id: &str, x, y, width, height| Place { id: id.into(), x, y, width, height };
        let mut choice = of(Layout::Custom);
        choice.aspect = 16. / 9.;
        choice.places =
            vec![place("right", 0., 0., 1., 1.), place("left", 0.7, 0.7, 0.5, 0.25), place("gone", 0., 0., 1., 1.)];
        let p = arrange(&three(), &choice).unwrap();
        assert_eq!((p.width, p.height), (1920, 1080));
        assert_eq!(p.parts.iter().map(|p| p.screen).collect::<Vec<_>>(), [1, 2]);
        // it is pushed back into the picture
        assert_eq!(p.parts[1].area, [960, 756, 960, 270]);
        // other names: by their order on the desk
        choice.places = vec![place("a", 0., 0., 0.5, 1.), place("b", 0.5, 0., 0.5, 1.)];
        assert_eq!(arrange(&three(), &choice).unwrap().parts.iter().map(|p| p.screen).collect::<Vec<_>>(), [2, 0]);
        // nothing placed yet: the desk
        choice.places.clear();
        choice.aspect = 0.;
        assert_eq!(arrange(&three(), &choice), arrange(&three(), &of(Layout::Desk)));
        // what the editor starts from gives the same picture again
        for layout in Layout::ALL {
            let from = arrange(&three(), &of(layout)).unwrap();
            choice.places = places_of(&from, &three());
            choice.aspect = from.width as f64 / from.height as f64;
            let again = arrange(&three(), &choice).unwrap();
            assert!(from.width.abs_diff(again.width) <= 4 && from.height.abs_diff(again.height) <= 4, "{layout:?}");
            for (a, b) in from.parts.iter().zip(&again.parts) {
                assert!(
                    a.screen == b.screen && a.area.iter().zip(b.area).all(|(a, b)| a.abs_diff(b) <= 4),
                    "{layout:?}"
                );
            }
        }
    }
    #[test]
    fn screens_can_be_left_out_and_nothing_gets_too_big() {
        let mut choice = of(Layout::Desk);
        choice.left_out = vec!["left".into(), "right".into()];
        let p = arrange(&three(), &choice).unwrap();
        assert_eq!((p.width, p.height, p.parts.len()), (2752, 1152, 1));
        choice.left_out.push("main".into());
        assert_eq!(arrange(&three(), &choice), None);
        assert_eq!(arrange(&[], &choice), None);
        let wide: Vec<_> = (0..4).map(|i| screen(&i.to_string(), i * 3840, 0, 3840, 2160, i == 0)).collect();
        for layout in Layout::ALL {
            let p = arrange(&wide, &of(layout)).unwrap();
            assert!(p.width <= 8192 && p.height <= 8192 && p.width % 2 == 0 && p.height % 2 == 0, "{layout:?}");
            assert_eq!(Layout::from_key(layout.key()), layout);
        }
    }
    #[test]
    fn a_dragged_place_keeps_its_shape_and_meets_the_edges() {
        let screens = [screen("a", 0, 0, 1920, 1080, true), screen("b", 1920, 0, 1920, 1080, false)];
        let place = |id: &str, x, y, width, height| Place { id: id.into(), x, y, width, height };
        let places = [place("a", 0., 0., 0.5, 0.5), place("b", 0.6, 0.6, 0.3, 0.3)];
        let (aspect, whole) = (16. / 9., Edges::default());
        let drag = |held, by| dragged(&places, 1, &screens, aspect, held, by);
        let near = |p: Place, x: f64, y: f64, w: f64| {
            let same = [(p.x, x), (p.y, y), (p.width, w), (p.height, w)].iter().all(|(a, b)| (a - b).abs() < 1e-9);
            assert!(same, "{p:?}, not {x} {y} {w}");
        };
        near(drag(whole, (-0.05, 0.02)), 0.55, 0.62, 0.3);
        // to the other one's right edge, and to the picture's bottom
        near(drag(whole, (-0.095, 0.098)), 0.5, 0.7, 0.3);
        // never out of the picture; the middle meets the middle
        near(drag(whole, (3., -3.)), 0.7, 0., 0.3);
        near(drag(whole, (-0.245, 0.03)), 0.35, 0.63, 0.3);
        // the corner and the edges: the opposite ones stay
        near(drag(Edges { right: true, bottom: true, ..whole }, (0.04, 0.05)), 0.6, 0.6, 0.35);
        near(drag(Edges { left: true, ..whole }, (-0.095, 0.)), 0.5, 0.6, 0.4);
        near(drag(Edges { top: true, ..whole }, (0., 0.1)), 0.6, 0.7, 0.2);
        near(drag(Edges { right: true, bottom: true, ..whole }, (-3., -3.)), 0.6, 0.6, SMALLEST);
        near(drag(Edges { right: true, bottom: true, ..whole }, (3., 3.)), 0.6, 0.6, 0.4);
        near(filling(&places[1], &screens, aspect), 0., 0., 1.);
        // another shape of the picture: everything keeps its own
        for p in reshaped(&places, aspect, 9. / 16.) {
            assert!(
                (p.width / p.height * (9. / 16.) - aspect).abs() < 1e-9 && p.y > 0.3 && p.y + p.height < 0.7,
                "{p:?}"
            );
        }
        let corner = small(&screens[1], aspect);
        assert!((corner.width - 0.24).abs() < 1e-9 && corner.x + corner.width < 1. && corner.y + corner.height < 1.);
        let tall = screen("t", 0, 0, 1080, 1920, false);
        assert!(small(&tall, aspect).height <= 0.45);
        let picture = Picture { width: 7280, height: 1440, parts: Vec::new() };
        assert_eq!((video_size(&picture, 0, 8192), video_size(&picture, 720, 4096)), ((7280, 1440), (3640, 720)));
        assert_eq!(video_size(&picture, 0, 4096), (4096, 810));
    }
    #[test]
    fn scaled_screens_still_touch() {
        let screen = |x, width, height| Screen { x, width, height, ..Default::default() };
        // 2560x1440 shown at 133 %, 3840x2160 at 200 %
        let mut desk = [screen(0, 1920, 1080), screen(1920, 1920, 1080)];
        in_pixels(&mut desk, &[Some((2560, 1440)), Some((3840, 2160))]);
        assert_eq!((desk[0].x, desk[0].width, desk[1].x, desk[1].width), (0, 3840, 3840, 3840));
        // a desktop that tells nothing: the sizes of the pictures, side by side
        let mut desk = [screen(0, 0, 0), screen(0, 0, 0), screen(0, 0, 0)];
        in_pixels(&mut desk, &[Some((1920, 1080)), None, Some((800, 600))]);
        let whole = arrange(&desk, &Choice::default()).unwrap();
        assert_eq!(whole.parts.iter().map(|p| p.screen).collect::<Vec<_>>(), [0, 2]);
    }
}
