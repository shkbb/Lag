//! How a picture gets from the card that captures to another one that encodes: there are two ways, and which one is
//! better depends on the PC. Nothing is assumed about the cards or their slots: both are tried with the first real
//! picture, and the numbers decide. The systems do the carrying (`crossing.rs`, `linux.rs`), the choice is made here.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Pictures of a trial; the first ones only fill the way.
pub const TRIAL: usize = 12;
/// A trial of a hopelessly slow way ends here.
pub const TRIAL_TIME: Duration = Duration::from_millis(120);
/// The share of a frame's time a way may need, so that a game has room to take more of the bus.
const ROOM: f64 = 0.6;
/// How many pictures pass between two looks at whether the bus still keeps up.
const LOOK: u32 = 240;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// The screen's picture goes over as it is, the encoding card converts and scales it. The least work for the
    /// capturing card (the one the game runs on), but 4 bytes a pixel of the screen on the bus (8 for HDR).
    Whole,
    /// The capturing card converts first, 1.5 bytes a pixel of the clip go over (3 for HDR).
    Converted,
}
impl Way {
    pub fn describe(self) -> &'static str {
        match self {
            Way::Whole => "another card, whole frames",
            Way::Converted => "another card, converted frames",
        }
    }
}

/// What a trial of a way showed, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trial {
    /// From one arriving picture to the next, as fast as they go.
    pub period: f64,
    /// What a picture takes of the capturing card.
    pub cost: f64,
}
/// The way for a clip with `frame` milliseconds a picture. When both keep up, the capturing card's work decides: a
/// smaller picture is no gain on a bus with room to spare. When only one does, that one; when none does, the faster.
fn choose(whole: Trial, converted: Trial, frame: f64) -> Way {
    let keeps_up = |t: Trial| t.period <= frame * ROOM;
    let better = match (keeps_up(whole), keeps_up(converted)) {
        (true, true) => whole.cost < converted.cost,
        (false, false) => whole.period < converted.period,
        (whole, _) => whole,
    };
    if better {
        Way::Whole
    } else {
        Way::Converted
    }
}

/// Everything the choice depends on: the two cards, the screen's picture, the clip's, the format, frames a second.
pub type Case = (String, String, (u32, u32), (u32, u32), u32, i32);
static CHOSEN: Mutex<Option<HashMap<Case, Way>>> = Mutex::new(None);
pub fn remember(case: Case, way: Way) {
    CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(case, way);
}
/// The way for this case, tried out once while Lag runs.
pub fn pick(case: Case, mut try_way: impl FnMut(Way) -> Result<Trial, String>) -> Way {
    if let Some(way) = CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.get(&case)) {
        return *way;
    }
    let frame = 1000. / case.5.max(1) as f64;
    let way = match (try_way(Way::Whole), try_way(Way::Converted)) {
        (Ok(whole), Ok(converted)) => {
            let way = choose(whole, converted, frame);
            log::info!(
                "[Crossing] {} -> {}, {}x{}, {frame:.1} ms a frame: whole {:.2} ms (card {:.2}), converted {:.2} ms (card {:.2}); {way:?} it is.",
                case.0, case.1, case.2 .0, case.2 .1, whole.period, whole.cost, converted.period, converted.cost
            );
            way
        }
        (whole, converted) => {
            let way = if whole.is_ok() { Way::Whole } else { Way::Converted };
            log::info!("[Crossing] a trial failed (whole: {whole:?}, converted: {converted:?}); {way:?} it is.");
            way
        }
    };
    remember(case, way);
    way
}

/// Whether the bus still keeps up while a game has it too.
#[derive(Default)]
pub struct Traffic {
    seen: u32,
    waited: u32,
}
impl Traffic {
    /// A picture had to wait for room.
    pub fn waited(&mut self) {
        self.waited += 1;
    }
    /// A picture was sent. true: too many had to wait lately.
    pub fn sent(&mut self) -> bool {
        self.seen += 1;
        if self.seen < LOOK {
            return false;
        }
        let crowded = self.waited * 8 > self.seen;
        *self = Self::default();
        crowded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial(period: f64, cost: f64) -> Trial {
        Trial { period, cost }
    }

    #[test]
    fn the_numbers_choose_the_way() {
        let frame = 1000. / 120.;
        // a wide bus: both keep up, the capturing card is spared
        assert_eq!(choose(trial(2.0, 1.7), trial(1.5, 3.1), frame), Way::Whole);
        // both keep up, converting costs that card less
        assert_eq!(choose(trial(2.0, 1.9), trial(1.5, 0.9), frame), Way::Converted);
        // a narrow bus: only the smaller pictures keep up
        assert_eq!(choose(trial(15.0, 1.7), trial(4.0, 3.1), frame), Way::Converted);
        // the same bus is wide enough for 30 frames a second
        assert_eq!(choose(trial(15.0, 1.7), trial(4.0, 3.1), 1000. / 30.), Way::Whole);
        // nothing keeps up: the faster one
        assert_eq!(choose(trial(20.0, 1.0), trial(9.0, 3.0), frame), Way::Converted);
    }
    #[test]
    fn a_case_is_tried_once_and_a_failed_way_is_not_taken() {
        let case = |fps| ("a".to_string(), "b".to_string(), (1, 1), (1, 1), 0, fps);
        let mut tries = 0;
        for _ in 0..2 {
            let way = pick(case(1), |way| {
                tries += 1;
                if way == Way::Whole {
                    Err("no".into())
                } else {
                    Ok(trial(1., 1.))
                }
            });
            assert_eq!(way, Way::Converted);
        }
        assert_eq!(tries, 2);
    }
    #[test]
    fn a_crowded_bus_is_noticed() {
        let mut calm = Traffic::default();
        assert!((0..1000).all(|_| !calm.sent()));
        let mut busy = Traffic::default();
        let noticed = (0..240).filter(|i| {
            if i % 4 == 0 {
                busy.waited();
            }
            busy.sent()
        });
        assert_eq!(noticed.count(), 1);
    }
}
