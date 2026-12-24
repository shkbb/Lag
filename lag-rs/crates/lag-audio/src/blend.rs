//! Several streams of one program played as one: a game may open one for its music and one for its effects.
//! Windows' process loopback does this itself; on Linux every stream of a program is captured on its own.
use std::collections::{HashMap, VecDeque};

/// How far the streams may be apart: packets of different streams never arrive together (40 ms, 48 kHz stereo).
const SPREAD: u64 = 2 * 48 * 40;

#[derive(Default)]
pub(crate) struct Blend {
    /// What is not given out yet; `start` is the position of its first sample.
    waiting: VecDeque<f32>,
    start: u64,
    /// How far each stream has written.
    at: HashMap<u32, u64>,
}
impl Blend {
    pub fn open(&mut self, stream: u32) {
        let end = self.end();
        self.at.insert(stream, end);
    }
    pub fn close(&mut self, stream: u32) {
        self.at.remove(&stream);
    }
    fn end(&self) -> u64 {
        self.start + self.waiting.len() as u64
    }
    pub fn add(&mut self, stream: u32, samples: impl Iterator<Item = f32>) {
        let end = self.end();
        let mut at = self.at.get(&stream).copied().unwrap_or(end);
        // it was silent for a while (a paused stream sends nothing): it goes on where the others are
        if at < self.start {
            at = end;
        }
        for v in samples {
            match self.waiting.get_mut((at - self.start) as usize) {
                Some(sum) => *sum += v,
                None => self.waiting.push_back(v),
            }
            at += 1;
        }
        self.at.insert(stream, at);
    }
    /// What no stream will add to any more. One stream alone waits for nothing.
    pub fn ready(&mut self) -> impl Iterator<Item = f32> + '_ {
        let keep = if self.at.len() > 1 { SPREAD } else { 0 };
        let n = (self.waiting.len() as u64).saturating_sub(keep) & !1;
        self.start += n;
        self.waiting.drain(..n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PACKET: usize = 960;
    fn packet(v: f32) -> impl Iterator<Item = f32> {
        std::iter::repeat_n(v, PACKET)
    }
    #[test]
    fn one_stream_passes_through_at_once() {
        let mut b = Blend::default();
        b.open(1);
        b.add(1, packet(0.5));
        assert_eq!(b.ready().collect::<Vec<_>>(), vec![0.5; PACKET]);
        assert_eq!(b.ready().count(), 0);
    }
    #[test]
    fn uneven_streams_are_added_without_holes() {
        let mut b = Blend::default();
        b.open(1);
        b.open(2);
        let mut out = Vec::new();
        for i in 0..200 {
            b.add(1, packet(0.25));
            // the second one comes in pairs
            if i % 2 == 1 {
                b.add(2, packet(0.5));
                b.add(2, packet(0.5));
            }
            out.extend(b.ready());
        }
        assert_eq!(out.len(), 200 * PACKET - SPREAD as usize);
        assert!(out.iter().all(|v| *v == 0.75));
    }
    #[test]
    fn a_paused_stream_holds_nothing_back_and_joins_again() {
        let mut b = Blend::default();
        b.open(1);
        b.open(2);
        b.add(2, packet(0.5));
        let mut n = 0;
        for _ in 0..100 {
            b.add(1, packet(0.25));
            n += b.ready().count();
        }
        assert_eq!(n, 100 * PACKET - SPREAD as usize);
        b.add(1, packet(0.25));
        b.add(2, packet(0.5)); // from here on, not into what is long gone
        b.close(1);
        let rest: Vec<_> = b.ready().collect();
        assert_eq!(rest.iter().filter(|v| **v == 0.5).count(), PACKET);
        b.close(2);
        assert_eq!(b.at.len(), 0);
    }
}
