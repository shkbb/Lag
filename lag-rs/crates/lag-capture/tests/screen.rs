//! Recording the screen on Linux without a screen (see `desktop`). Skipped where PipeWire, D-Bus or GStreamer is not
//! installed.
#![cfg(target_os = "linux")]
use lag_capture::linux::readback::Readback;
use lag_capture::linux::{
    convert::{unpack, Converter, Rows},
    portal::Refusal,
    screen::{Capture, Screen},
};
use lag_capture::{Device, Frame};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

mod desktop;
use desktop::{until, Desktop, Options, Portal, User};

/// Luma, blue, red of the middle of a frame.
fn colour(device: &Device, frame: &Frame) -> [u8; 3] {
    let (mut y, mut uv) = (vec![0u8; 64 * 32], vec![0u8; 64 * 16]);
    let rows = |v: &mut Vec<u8>| Rows { data: v.as_mut_ptr(), pitch: 64 };
    let mut way = Readback::new(device);
    Converter::new(device, 64, 32).send(frame, &mut way, ()).unwrap();
    way.arrived(true, |sent, ()| unsafe { unpack(sent, (64, 32), rows(&mut y), rows(&mut uv)) }).unwrap().unwrap();
    [y[64 * 16 + 32], uv[64 * 8 + 32], uv[64 * 8 + 33]]
}
/// The same of other places (0..1, 0..1).
fn places<const N: usize>(device: &Device, frame: &Frame, at: [(f64, f64); N]) -> [[u8; 3]; N] {
    let (w, h) = (frame.width & !1, frame.height & !1);
    let pitch = w as usize;
    let (mut luma, mut chroma) = (vec![0u8; pitch * h as usize], vec![0u8; pitch * h as usize / 2]);
    let rows = |v: &mut Vec<u8>| Rows { data: v.as_mut_ptr(), pitch };
    let mut way = Readback::new(device);
    Converter::new(device, w, h).send(frame, &mut way, ()).unwrap();
    way.arrived(true, |sent, ()| unsafe { unpack(sent, (w, h), rows(&mut luma), rows(&mut chroma)) }).unwrap().unwrap();
    at.map(|(x, y)| {
        let (x, y) = ((x * w as f64) as usize / 2 * 2, (y * h as f64) as usize / 2 * 2);
        [luma[y * pitch + x], chroma[y / 2 * pitch + x], chroma[y / 2 * pitch + x + 1]]
    })
}
fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3)
}

#[test]
fn the_screen_is_recorded_with_permission() {
    let Ok(device) = Device::new(-1).map_err(|e| eprintln!("skipped: {e}")) else { return };
    let Some(mut desktop) = Desktop::start() else {
        eprintln!("skipped: PipeWire or D-Bus is not installed");
        return;
    };
    let (Some(red), Some(blue)) =
        (desktop.show("one", "0xffff0000", (640, 360)), desktop.show("two", "0xff0000ff", (802, 450)))
    else {
        eprintln!("skipped: GStreamer is not installed");
        return;
    };
    // SAFETY: the only test of this program, before any other thread of it reads the environment.
    unsafe { desktop.move_in() };
    let portal = Portal::open(&desktop, red);
    let state = portal.state.clone();
    let last = |what: &str| -> Options {
        let state = state.lock().unwrap();
        let found = state.asked.iter().rev().find(|a| a.0 == what).unwrap();
        found.1.iter().map(|(k, v)| (k.clone(), v.try_clone().unwrap())).collect()
    };
    let number = |o: &Options, k: &str| o.get(k).map(|v| v.downcast_ref::<u32>().unwrap());

    // the first time: nothing is remembered, the pointer is wanted
    let screen = Arc::new(Screen::open(&device, true, 120, None, &|| true).unwrap());
    assert_eq!((screen.width, screen.height), (640, 360), "the picture's size, not the portal's");
    let asked = last("SelectSources");
    assert_eq!(
        (number(&asked, "cursor_mode"), number(&asked, "persist_mode"), number(&asked, "types")),
        (Some(2), Some(2), Some(1))
    );
    assert!(!asked.contains_key("restore_token"));

    let seen = Arc::new((AtomicUsize::new(0), Mutex::new([0u8; 3])));
    let taker = || {
        let (seen, device) = (seen.clone(), device.clone());
        Box::new(move |frame: &Frame, _| {
            *seen.1.lock().unwrap() = colour(&device, frame);
            seen.0.fetch_add(1, Ordering::Relaxed);
        })
    };
    let mut first = Capture::start(&screen, taker());
    assert_eq!(seen.0.load(Ordering::Relaxed), 1, "the frame that waited comes at once");
    std::thread::sleep(Duration::from_secs(1));
    let n = seen.0.load(Ordering::Relaxed);
    assert!((40..=80).contains(&n), "{n} frames in a second of 60 fps");
    assert!(near(*seen.1.lock().unwrap(), [63, 102, 240]), "red: {:?}", seen.1.lock().unwrap());
    // another one takes over; stopping the first does not disturb it
    let mut second = Capture::start(&screen, taker());
    first.stop();
    let n = seen.0.load(Ordering::Relaxed);
    until("frames after the change", || seen.0.load(Ordering::Relaxed) > n + 5);
    second.stop();
    let n = seen.0.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen.0.load(Ordering::Relaxed), n, "stopped is stopped");
    assert!(screen.is_live());
    let session = state.lock().unwrap().session.clone();
    drop((first, second, screen));
    until("the end of the permission", || state.lock().unwrap().closed.contains(&session));

    // the next time the desktop is reminded of its answer; another screen, no pointer
    state.lock().unwrap().node = blue;
    let screen = Arc::new(Screen::open(&device, false, 60, None, &|| true).unwrap());
    let asked = last("SelectSources");
    assert_eq!(asked["restore_token"].downcast_ref::<String>().unwrap(), "token-0");
    assert_eq!(number(&asked, "cursor_mode"), Some(1));
    assert_eq!((screen.width, screen.height), (802, 450));
    let _capture = Capture::start(&screen, taker());
    until("blue", || near(*seen.1.lock().unwrap(), [32, 240, 118]));
    // the user ends it from the desktop's indicator
    portal.take_back();
    until("the news of the end", || !screen.is_live());

    state.lock().unwrap().user = User::SaysNo;
    assert_eq!(Screen::open(&device, true, 60, None, &|| true).err(), Some(Refusal::Refused));
    // nobody answers and Lag is closed meanwhile
    state.lock().unwrap().user = User::IsAway;
    let start = Instant::now();
    let refused = Screen::open(&device, true, 60, None, &|| start.elapsed() < Duration::from_millis(500)).err();
    assert_eq!(refused, Some(Refusal::Refused));
    until("the question to be taken back", || state.lock().unwrap().closed.iter().any(|c| c.contains("/request/")));
    lag_capture::linux::portal::forget();
    state.lock().unwrap().user = User::Agrees;
    drop(Screen::open(&device, true, 60, None, &|| true).unwrap());
    assert!(!last("SelectSources").contains_key("restore_token"), "forgotten on request");

    // several screens at once: one picture, laid out as they stand on the desk
    state.lock().unwrap().more = vec![(red, (0, 0), (640, 360)), (blue, (640, 0), (802, 450))];
    let choice = lag_core::screens::Choice::default();
    let screen = Arc::new(Screen::open(&device, true, 60, Some(&choice), &|| true).unwrap());
    let asked = last("SelectSources");
    assert!(asked["multiple"].downcast_ref::<bool>().unwrap() && !asked.contains_key("restore_token"));
    assert_eq!((screen.width, screen.height), (1442, 450));
    let sides = Arc::new((AtomicUsize::new(0), Mutex::new([[0u8; 3]; 3])));
    let (seen, card) = (sides.clone(), device.clone());
    let _both = Capture::start(
        &screen,
        Box::new(move |frame: &Frame, _| {
            // looking at a picture takes longer than making it
            if seen.0.fetch_add(1, Ordering::Relaxed) % 20 == 10 {
                *seen.1.lock().unwrap() = places(&card, frame, [(0.2, 0.3), (0.7, 0.5), (0.2, 0.95)]);
            }
        }),
    );
    std::thread::sleep(Duration::from_secs(1));
    let n = sides.0.load(Ordering::Relaxed);
    assert!((70..=140).contains(&n), "{n} pictures in a second of two screens of 60 fps");
    let [left, right, below] = *sides.1.lock().unwrap();
    assert!(near(left, [63, 102, 240]) && near(right, [32, 240, 118]) && near(below, [16, 128, 128]), "{left:?} {right:?} {below:?}");
}
