//! Port of `CadenceGrid.cs`: the "VFR stabiliser" that snaps frame timestamps onto a 1/fps grid.
//!
//! Each frame goes to the NEAREST slot. If that one is filled already, a frame that came clearly later than it takes
//! the next slot (so it is moved by three quarters of a step at most): games and several screens at once deliver
//! unevenly, two frames now and none a moment later, and dropping the second one lost a picture and left a hole. Any
//! other is dropped (this also enforces the fps cap); an empty slot leaves a double-length interval, exactly like a
//! genuinely missed frame. Slot positions are derived from `fps` (not from a
//! rounded step) so rates like 165 fps (6060.6 us) never drift against the audio clock.
//!
//! Driven by the single capture thread; only [`CadenceGrid::take_collisions`] may be called from another
//! thread (the stats logger), hence the atomic counter.

use std::sync::atomic::{AtomicI64, Ordering};

/// How much later than a filled slot a frame has to come to get the next one, in millionths of a step. Less would show
/// more frames too late, more would drop more of them.
const LATE: i64 = 250_000;

pub struct CadenceGrid {
    fps: i64,
    origin_us: i64,
    pinned: bool,
    last_slot: Option<i64>,
    collisions: AtomicI64,
}

impl CadenceGrid {
    /// `fps` = slots per second (the frame-rate cap); `<= 0` disables snapping.
    pub fn new(fps: i64) -> Self {
        Self { fps, origin_us: 0, pinned: false, last_slot: None, collisions: AtomicI64::new(0) }
    }

    pub fn enabled(&self) -> bool {
        self.fps > 0
    }

    pub fn fps(&self) -> f64 {
        self.fps as f64
    }

    /// Nominal slot spacing in us (reporting only).
    pub fn step_us(&self) -> i64 {
        if self.fps > 0 {
            1_000_000 / self.fps
        } else {
            0
        }
    }

    /// Re-anchor on the next frame (new capture session, resume after pause).
    pub fn repin(&mut self) {
        self.pinned = false;
        self.last_slot = None;
    }

    /// Reads and clears the collision counter.
    pub fn take_collisions(&self) -> i64 {
        self.collisions.swap(0, Ordering::Relaxed)
    }

    /// `pts_us` snapped to the grid, or `None` when there is no slot for it (C# returned `Drop = -1`).
    pub fn snap(&mut self, pts_us: i64) -> Option<i64> {
        if self.fps <= 0 {
            return Some(pts_us);
        }
        if !self.pinned {
            self.origin_us = pts_us;
            self.pinned = true;
            self.last_slot = None;
        }
        let delta = pts_us - self.origin_us;
        // Round half away from zero, identical to the C# integer maths.
        let mut slot = if delta >= 0 {
            (delta * self.fps + 500_000) / 1_000_000
        } else {
            (delta * self.fps - 500_000) / 1_000_000
        };
        if let Some(last) = self.last_slot {
            if slot <= last && delta * self.fps >= last * 1_000_000 + LATE {
                slot = last + 1;
            }
            if slot <= last {
                self.collisions.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        }
        self.last_slot = Some(slot);
        // div_euclid: C# truncated toward zero for negative slots (a frame before the origin landed up
        // to one step late). Negative slots only happen if the clock steps backwards, which the engine
        // clock never does; for every real (non-negative) slot the result is identical to C#.
        Some(self.origin_us + (slot * 1_000_000).div_euclid(self.fps))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_grid_passes_through() {
        let mut g = CadenceGrid::new(0);
        assert_eq!(g.snap(12345), Some(12345));
        assert!(!g.enabled());
    }

    #[test]
    fn snaps_to_nearest_slot_and_drops_collisions() {
        let mut g = CadenceGrid::new(100); // 10 ms grid
        assert_eq!(g.snap(1_000_000), Some(1_000_000)); // pins origin
        assert_eq!(g.snap(1_010_400), Some(1_010_000)); // nearest slot 1
        assert_eq!(g.snap(1_012_000), None); // still slot 1 -> dropped
        assert_eq!(g.snap(1_034_999), Some(1_030_000)); // slot 3 (slot 2 empty = missed frame)
        assert_eq!(g.take_collisions(), 1);
        assert_eq!(g.take_collisions(), 0);
    }

    #[test]
    fn a_frame_too_many_fills_the_next_slot() {
        let mut g = CadenceGrid::new(100); // 10 ms grid
        assert_eq!(g.snap(0), Some(0));
        assert_eq!(g.snap(4_000), Some(10_000)); // two at once, and the next one comes late
        assert_eq!(g.snap(18_000), Some(20_000));
        assert_eq!(g.snap(21_000), None); // hardly later than the last one
        assert_eq!(g.snap(24_000), Some(30_000));
        assert_eq!(g.snap(26_000), None); // never more than one slot ahead
        assert_eq!(g.take_collisions(), 2);
    }

    /// A game of 55 fps and two more screens, none of them even: about 85 pictures a second for 60 slots.
    #[test]
    fn uneven_sources_leave_few_holes() {
        let mut seed = 7u64;
        let mut random = |range: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as i64 % (2 * range) - range
        };
        let mut frames = Vec::new();
        for (fps, uneven) in [(55, 7_000), (20, 15_000), (10, 30_000)] {
            frames.extend((1..fps * 20).map(|i| i * 1_000_000 / fps + random(uneven)));
        }
        frames.sort_unstable();
        let mut g = CadenceGrid::new(60);
        let slots: Vec<i64> = frames.iter().filter_map(|&t| g.snap(t)).collect();
        assert!(slots.windows(2).all(|w| w[1] > w[0]));
        let holes = slots.windows(2).filter(|w| w[1] - w[0] > 17_000).count();
        assert!(holes * 100 < slots.len() * 5, "{holes} holes in {} frames", slots.len());
    }

    /// Twice as many frames as slots: the cap holds and the intervals stay even.
    #[test]
    fn a_fast_screen_stays_capped_and_even() {
        let mut g = CadenceGrid::new(60);
        let slots: Vec<i64> = (0..1200).filter_map(|i| g.snap(i * 1_000_000 / 120 + (i * 7919) % 600)).collect();
        assert!((599..=601).contains(&slots.len()), "{}", slots.len());
        assert!(slots.windows(2).all(|w| (16_666..=16_667).contains(&(w[1] - w[0]))));
    }

    #[test]
    fn no_drift_at_165fps_over_an_hour() {
        let mut g = CadenceGrid::new(165);
        let start = 5_000_000;
        let mut last = 0;
        let mut origin = None;
        let n: i64 = 165 * 3600;
        for i in 0..n {
            // Ideal 165 fps arrival with +/-1.5 ms jitter.
            let ideal = start + (i * 1_000_000) / 165;
            let jitter = (i * 7919) % 3000 - 1500;
            if let Some(p) = g.snap(ideal + jitter) {
                origin.get_or_insert(p);
                last = p;
            }
        }
        // The grid is anchored on the first frame (incl. its jitter); measure drift from there.
        let expected_last = origin.unwrap() + ((n - 1) * 1_000_000) / 165;
        assert!((last - expected_last).abs() <= 1, "drift {} us", last - expected_last);
    }

    #[test]
    fn repin_reanchors() {
        let mut g = CadenceGrid::new(100);
        g.snap(0);
        g.repin();
        assert_eq!(g.snap(7_777), Some(7_777));
    }
}
