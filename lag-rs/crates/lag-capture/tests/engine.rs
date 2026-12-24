//! The whole engine on Linux: a screen through the portal, sound, a game that starts and ends, clips on disk.
//! Everything around it is the test's own (see `desktop`); skipped where its programs are not installed.
#![cfg(target_os = "linux")]
use lag_capture::{
    engine::{CaptureMode, EngineOptions, ReplayEngine},
    Device,
};
use std::{path::PathBuf, process::Command, sync::Arc, time::Duration};

mod desktop;
use desktop::{until, Desktop, Portal};

fn tool(name: &str, args: &[&str]) -> Vec<u8> {
    let program = PathBuf::from(std::env::var_os("LAG_FFMPEG_DIR").unwrap()).join("bin").join(name);
    let out = Command::new(program).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}
struct Clip {
    seconds: f64,
    size: String,
    /// Red, green, blue in the middle of the clip.
    colour: [u8; 3],
    /// The loudest sample, 0 = no sound track.
    loudest: f32,
    frames: usize,
}
fn read(path: &str) -> Clip {
    let probe = |what: &str, stream: &str| {
        let out =
            tool("ffprobe", &["-v", "error", "-select_streams", stream, "-show_entries", what, "-of", "csv=p=0", path]);
        String::from_utf8(out).unwrap().trim().to_owned()
    };
    let seconds: f64 = probe("format=duration", "v").parse().unwrap();
    let middle = (seconds / 2.).to_string();
    let one = ["-frames:v", "1", "-vf", "scale=1:1:flags=area,format=rgb24", "-f", "rawvideo", "-"];
    let pixel = tool("ffmpeg", &[&["-v", "error", "-ss", &middle, "-i", path][..], &one].concat());
    let sound = match probe("stream=codec_name", "a").is_empty() {
        true => Vec::new(),
        false => tool("ffmpeg", &["-v", "error", "-i", path, "-map", "0:a:0", "-f", "f32le", "-"]),
    };
    let loudest = sound.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b).abs()).fold(0., f32::max);
    Clip {
        seconds,
        size: probe("stream=width,height", "v"),
        colour: pixel.try_into().unwrap(),
        loudest,
        frames: probe("packet=pts", "v").lines().count(),
    }
}

/// Ends with the test, also with a failed one.
struct Game(std::process::Child);
impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_replay_is_recorded_from_the_desktop_through_a_game() {
    if let Err(e) = Device::new(-1) {
        return eprintln!("skipped: {e}");
    }
    let Some(mut desktop) = Desktop::start() else { return eprintln!("skipped: PipeWire or D-Bus is not installed") };
    let Some(screen) = desktop.show("one", "0xffff0000", (1280, 720)) else {
        return eprintln!("skipped: GStreamer is not installed");
    };
    // SAFETY: the only test of this program, before any other thread of it reads the environment.
    unsafe { desktop.move_in() };
    let sound = desktop.play().is_some();
    let portal = Portal::open(&desktop, screen);
    let clips = desktop.folder.join("clips");
    let options = || EngineOptions {
        library_path: clips.to_string_lossy().into_owned(),
        buffer_seconds: 30.,
        target_height: 360,
        max_fps: 60,
        mode: CaptureMode::AutoGame,
        microphone_id: Some(String::new()),
        audio_enabled: sound,
        ..EngineOptions::default()
    };
    assert!(ReplayEngine::is_available());
    let engine = ReplayEngine::new(Arc::new(|_| {}));
    engine.start(options()).unwrap();
    until("the recording", || engine.status().frames_encoded > 30);
    let status = engine.status();
    assert!(status.target_active && !status.target_is_game, "{status:?}");
    std::thread::sleep(Duration::from_secs(2));

    // a game starts: the same recording goes on and has its name
    let game = desktop.folder.join("cs2");
    std::fs::copy("/bin/sleep", &game).unwrap();
    let game = Game(Command::new(game).arg("60").spawn().unwrap());
    until("the game to be seen", || engine.status().target_is_game);
    assert_eq!(engine.status().target_name, "Counter-Strike 2");
    std::thread::sleep(Duration::from_secs(1));
    let path = engine.save_replay().unwrap();
    let clip = read(&path);
    println!(
        "{}: {:.1}s, {} frames, sound {:.2}",
        engine.status().friendly_encoder,
        clip.seconds,
        clip.frames,
        clip.loudest
    );
    assert!(clip.seconds > 3. && clip.seconds < 15., "{}", clip.seconds);
    let fps = clip.frames as f64 / clip.seconds;
    assert!((50. ..=62.).contains(&fps), "{fps} fps");
    assert_eq!(clip.size, "640,360");
    let [r, g, b] = clip.colour;
    assert!(r > 245 && g < 10 && b < 10, "{:?}", clip.colour);
    assert!(!sound || (0.15..0.4).contains(&clip.loudest), "loudest {}", clip.loudest);
    assert_eq!(portal.times_asked(), 1, "the screen is asked for once");

    // and ends: back to the desktop, still without a question
    drop(game);
    until("the desktop again", || !engine.status().target_is_game);
    assert!(engine.status().target_active);
    let longer = read(&engine.save_replay().unwrap());
    assert!(longer.seconds > clip.seconds, "one recording throughout");
    assert_eq!(portal.times_asked(), 1);

    // the user ends the sharing in the desktop: Lag stops, keeps what it has and does not ask again by itself
    portal.take_back();
    until("the end of the recording", || !engine.status().target_active);
    std::thread::sleep(Duration::from_secs(3));
    assert!(!engine.status().target_active);
    assert_eq!(portal.times_asked(), 1);
    assert!(engine.save_replay().is_ok(), "what was recorded can still be saved");
    engine.stop();
    engine.start(options()).unwrap();
    until("the recording after a new start", || engine.status().target_active);
    assert_eq!(portal.times_asked(), 2);
    let session = portal.state.lock().unwrap().session.clone();
    engine.stop();
    until("the permission to be given back", || portal.state.lock().unwrap().closed.contains(&session));
}
