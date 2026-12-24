// WASAPI and process loopback: Windows only (docs/LINUX.md)
#![cfg(windows)]
//! Headless parity checks for the WASAPI capture services. The encoder's tests are in encoding.rs.
mod common;
use common::decode;
use lag_audio::{PcmFormat, ProcessLoopbackCapture, ProcessLoopbackMode};
use std::time::Duration;

#[test]
fn qpc_clock_freezes_and_resumes() {
    let c = lag_audio::clock::EngineClock::new();
    std::thread::sleep(Duration::from_millis(5));
    let before = c.engine_now_us();
    assert!(before > 0);
    c.set_paused(true);
    let paused = c.engine_now_us();
    std::thread::sleep(Duration::from_millis(20));
    assert!((c.engine_now_us() - paused).abs() <= 1);
    c.set_paused(false);
    assert!((c.engine_now_us() - paused).abs() < 5000);
    std::thread::sleep(Duration::from_millis(5));
    assert!(c.engine_now_us() > paused + 1000);
}

#[test]
fn audio_session_timer_pause_and_finish_without_real_capture() {
    use std::sync::{Arc, Mutex};
    let clock = Arc::new(lag_audio::clock::EngineClock::new());
    let packets = Arc::new(Mutex::new(Vec::new()));
    let out = packets.clone();
    let options = lag_audio::AudioSourceOptions {
        system_enabled: false,
        microphone_id: Some(String::new()),
        ..Default::default()
    };
    let mut session = lag_audio::tracks::AudioSession::start(
        options,
        Arc::new(lag_audio::AudioControls::default()),
        true,
        clock.clone(),
        move |p| {
            out.lock().unwrap().push(p);
        },
    )
    .unwrap();
    // Exercise the timer without opening either real endpoint.
    std::thread::sleep(Duration::from_millis(230));
    clock.set_paused(true);
    session.pump();
    let before = packets.lock().unwrap().len();
    assert!(before >= 12);
    std::thread::sleep(Duration::from_millis(120));
    session.pump();
    assert_eq!(packets.lock().unwrap().len(), before);
    clock.set_paused(false);
    std::thread::sleep(Duration::from_millis(30));
    session.pump();
    session.finish().unwrap();
    let count = packets.lock().unwrap().len();
    session.finish().unwrap();
    assert_eq!(packets.lock().unwrap().len(), count);
    let packets = packets.lock().unwrap();
    for index in 0..2 {
        let pts: Vec<_> = packets.iter().filter(|p| p.track_index == index).map(|p| p.packet.pts_us).collect();
        assert!(pts.len() >= 10);
        assert!(pts.windows(2).all(|w| w[1] > w[0]));
    }
    assert!(session.tracks().specs()[2].stream.is_none());
}
#[test]
fn enumerate_and_open_default_render_loopback_200ms() {
    let devices = lag_audio::devices::enumerate_devices().unwrap();
    assert!(devices.iter().any(|d| !d.is_capture));
    assert!(devices.iter().all(|d| !d.id.is_empty()));
    // Process bytes synchronously and discard; never persist or play real user audio.
    let options = lag_audio::AudioSourceOptions { microphone_id: Some(String::new()), ..Default::default() };
    let mut source = lag_audio::AudioSource::start(options, |_, _| {}, |_, _| {}).unwrap();
    assert!(source.game_format().sample_rate > 0);
    std::thread::sleep(Duration::from_millis(200));
    source.stop();
}
#[test]
fn process_loopback_opens_own_silent_tree_200ms() {
    let mut c = ProcessLoopbackCapture::start(std::process::id(), ProcessLoopbackMode::IncludeTree, |_| {}).unwrap();
    assert_eq!(c.format(), PcmFormat::SYSTEM);
    std::thread::sleep(Duration::from_millis(200));
    c.stop();
    let mut c = ProcessLoopbackCapture::start(std::process::id(), ProcessLoopbackMode::ExcludeTree, |_| {}).unwrap();
    c.stop();
}

#[test]
fn device_notifications_register_and_unregister_headlessly() {
    let watcher = lag_audio::devices::AudioDeviceWatcher::new(|| {}).unwrap();
    drop(watcher);
    let apps = lag_audio::sessions::get_active_audio_apps();
    let mut names = std::collections::HashSet::new();
    for app in apps {
        assert!(!app.exe_name.is_empty());
        assert!(!app.display_name.is_empty());
        assert!(names.insert(app.exe_name.to_lowercase()));
    }
}
#[test]
#[ignore = "explicit diagnostic: LAG_PROCTEST=<pid>, samples selected process for 5s"]
fn process_loopback_five_second_self_test() {
    ProcessLoopbackCapture::self_test(std::env::var("LAG_PROCTEST").unwrap().parse().unwrap()).unwrap();
}
#[test]
#[ignore = "explicit diagnostic: LAG_MFPROBE=file1;file2 (existing clips)"]
fn windows_audio_track_probe() {
    assert!(!std::env::var("LAG_MFPROBE").unwrap().is_empty());
    lag_audio::playback_probe::run_from_env();
}

#[test]
fn windows_probe_generated_separate_tracks_selects_all() {
    use std::os::windows::process::CommandExt;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target/audio-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("tracks probe #{}.mp4", std::process::id()));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(file.clone());
    let result = std::process::Command::new(root.join("../../../InstantReplay/ffmpeg/ffmpeg.exe"))
        .creation_flags(0x08000000) // CREATE_NO_WINDOW: headless fixture generation only.
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x64:r=10:d=1",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=sample_rate=48000:duration=1:seed=42",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "1:a",
            "-map",
            "1:a",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-b:a:0",
            "192k",
            "-b:a:1",
            "160k",
            "-b:a:2",
            "160k",
            "-metadata:s:a:0",
            "title=All",
            "-metadata:s:a:1",
            "title=System",
            "-metadata:s:a:2",
            "title=Microphone",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            "-disposition:a:2",
            "0",
        ])
        .arg(&file)
        .output()
        .unwrap();
    assert!(result.status.success(), "fixture generation: {}", String::from_utf8_lossy(&result.stderr));
    let report = lag_audio::playback_probe::probe(file.to_str().unwrap()).unwrap();
    assert_eq!(report.tracks.len(), 3);
    assert_eq!(report.selected_index, 0, "Windows must select the highest bitrate All mix: {report:?}");
    assert!(report.tracks[0].bitrate > report.tracks[1].bitrate);
    assert!(report.tracks[0].bitrate > report.tracks[2].bitrate);
}

/// Opt-in only. No microphone, playback, files or changes to the running recorder.
#[test]
#[ignore = "requires LAG_TEST_GAME_PID and Discord"]
fn live_game_and_discord_stems() {
    use lag_audio::{clock::EngineClock, tracks::AudioSession, AudioSourceOptions};
    use std::sync::{Arc, Mutex};
    let pid = std::env::var("LAG_TEST_GAME_PID").unwrap().parse().unwrap();
    let packets = Arc::new(Mutex::new([Vec::new(), Vec::new(), Vec::new(), Vec::new()]));
    let sink = packets.clone();
    let options = AudioSourceOptions {
        game_pid: pid,
        apps_mode: true,
        apps: vec![("Discord.exe".into(), 1.)],
        microphone_id: Some(String::new()),
        ..Default::default()
    };
    let mut session = AudioSession::start(options, Default::default(), true, Arc::new(EngineClock::new()), move |p| {
        sink.lock().unwrap()[p.track_index].push(p.packet);
    })
    .unwrap();
    std::thread::sleep(Duration::from_secs(6));
    session.finish().unwrap();
    let specs = session.tracks().specs();
    assert_eq!(specs.len(), 4);
    let data = packets.lock().unwrap();
    assert!(data[2].is_empty());
    for i in [0, 1, 3] {
        let stream = specs[i].stream.as_ref().unwrap();
        let pcm = decode(&data[i], &stream.extra_data);
        let peak = pcm.iter().fold(0f32, |v, x| v.max(x.abs()));
        println!("{} packets={} peak={peak}", specs[i].name, data[i].len());
        assert!(data[i].len() > 250 && data[i].len() == data[0].len());
    }
}

/// A helper process for the test below, not a test: plays a sine that is far too quiet to be noticed (-54 dB).
#[test]
#[ignore = "helper process of live_sound_follows_the_game"]
fn tone_player() {
    use windows::Win32::{Media::Audio::*, System::Com::*};
    let Ok(freq) = std::env::var("LAG_TONE") else { return };
    let freq: f64 = freq.parse().unwrap();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let client: IAudioClient =
            en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let format = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 384000,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None).unwrap();
        let size = client.GetBufferSize().unwrap();
        let render: IAudioRenderClient = client.GetService().unwrap();
        client.Start().unwrap();
        let mut at = 0u64;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            let free = size - client.GetCurrentPadding().unwrap();
            if free > 0 {
                let out =
                    std::slice::from_raw_parts_mut(render.GetBuffer(free).unwrap().cast::<f32>(), free as usize * 2);
                for frame in out.as_chunks_mut::<2>().0 {
                    *frame = [(at as f64 * freq / 48000. * std::f64::consts::TAU).sin() as f32 * 0.002; 2];
                    at += 1;
                }
                render.ReleaseBuffer(free, 0).unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Tone(std::process::Child);
impl Tone {
    fn start(exe: &std::path::Path, freq: u32) -> Self {
        use std::os::windows::process::CommandExt;
        let child = std::process::Command::new(exe)
            .args(["--exact", "tone_player", "--ignored"])
            .env("LAG_TONE", freq.to_string())
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(700));
        Self(child)
    }
}
impl Drop for Tone {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How loud `freq` is in `pcm` (amplitude, Goertzel).
fn level(pcm: &[f32], freq: u32) -> f64 {
    let w = f64::from(freq) / 48000. * std::f64::consts::TAU;
    let (mut a, mut b) = (0f64, 0f64);
    for v in pcm {
        (a, b) = (f64::from(*v) + 2. * w.cos() * a - b, a);
    }
    (a * a + b * b - 2. * w.cos() * a * b).max(0.).sqrt() * 2. / pcm.len() as f64
}

/// The owner's bug of 2026-12-21 with real processes and real WASAPI: ONE session, the recorded game changes,
/// closes and comes back with a new PID, an app starts late and restarts. No window, no microphone, no files.
/// cargo test -p lag-audio --test audio live_sound_follows -- --ignored --nocapture
#[test]
#[ignore = "plays very quiet tones on the default output"]
fn live_sound_follows_the_game() {
    use lag_audio::{clock::EngineClock, tracks::AudioSession, AudioSourceOptions};
    use std::sync::{Arc, Mutex};
    const A: u32 = 9000;
    const B: u32 = 10000;
    const APP: u32 = 11000;
    const APP_AGAIN: u32 = 12000;
    let me = std::env::current_exe().unwrap();
    let app_exe = me.with_file_name(format!("lag_tone_app_{}.exe", std::process::id()));
    std::fs::copy(&me, &app_exe).unwrap();
    let packets = Arc::new(Mutex::new(Vec::new()));
    let sink = packets.clone();
    let options = AudioSourceOptions {
        by_target: true,
        system_enabled: false,
        apps: vec![(app_exe.file_name().unwrap().to_string_lossy().into_owned(), 1.)],
        microphone_id: Some(String::new()),
        ..Default::default()
    };
    let clock = Arc::new(EngineClock::new());
    let mut session = AudioSession::start(options, Default::default(), true, clock.clone(), move |p| {
        if p.track_index == 0 {
            sink.lock().unwrap().push(p.packet);
        }
    })
    .unwrap();
    // (what is recorded, from, to, the tones that must be heard)
    let mut parts: Vec<(&str, i64, i64, Vec<u32>)> = Vec::new();
    let mut part = |name, heard: &[u32]| {
        // the first moment after a change is the change itself
        std::thread::sleep(Duration::from_millis(600));
        let from = clock.engine_now_us();
        std::thread::sleep(Duration::from_millis(1500));
        parts.push((name, from, clock.engine_now_us(), heard.to_vec()));
    };
    let a = Tone::start(&me, A);
    part("desktop, game A runs unrecorded", &[]);
    session.set_game(a.0.id());
    part("game A", &[A]);
    let app = Tone::start(&app_exe, APP);
    std::thread::sleep(Duration::from_secs(4));
    part("game A, the app started late", &[A, APP]);
    drop(a);
    session.set_game(0);
    part("desktop", &[]);
    let b = Tone::start(&me, B);
    session.set_game(b.0.id());
    part("game B", &[B, APP]);
    drop(app);
    let app = Tone::start(&app_exe, APP_AGAIN);
    std::thread::sleep(Duration::from_secs(4));
    part("game B, the app restarted", &[B, APP_AGAIN]);
    let a = Tone::start(&me, A);
    session.set_game(a.0.id());
    part("game A again, B still plays", &[A, APP_AGAIN]);
    drop((a, b, app));
    session.finish().unwrap();
    let _ = std::fs::remove_file(&app_exe);

    let packets = packets.lock().unwrap();
    assert!(packets.windows(2).all(|w| (w[1].pts_us - w[0].pts_us - 21333).abs() <= 1), "a hole in the track");
    let pcm = decode(&packets, &session.tracks().specs()[0].stream.as_ref().unwrap().extra_data);
    let mut wrong = Vec::new();
    for (name, from, to, heard) in parts {
        let at = |us: i64| ((us - packets[0].pts_us) * 48 / 1000) as usize;
        let part = &pcm[at(from)..at(to).min(pcm.len())];
        let levels: Vec<_> = [A, B, APP, APP_AGAIN].iter().map(|f| (*f, level(part, *f))).collect();
        println!("{name}: {}", levels.iter().map(|(f, l)| format!("{f} Hz {l:.5}")).collect::<Vec<_>>().join("  "));
        for (f, l) in levels {
            if if heard.contains(&f) { l < 0.0010 } else { l > 0.0001 } {
                wrong.push(format!("{name}: {f} Hz = {l:.5}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same with "the desktop = everything the PC plays" switched on: the whole system on the desktop, only the
/// game while a game is recorded.
#[test]
#[ignore = "plays very quiet tones on the default output"]
fn live_desktop_records_everything_and_a_game_only_itself() {
    use lag_audio::{clock::EngineClock, tracks::AudioSession, AudioSourceOptions};
    use std::sync::{Arc, Mutex};
    let me = std::env::current_exe().unwrap();
    let packets = Arc::new(Mutex::new(Vec::new()));
    let sink = packets.clone();
    let options = AudioSourceOptions { by_target: true, microphone_id: Some(String::new()), ..Default::default() };
    let clock = Arc::new(EngineClock::new());
    let mut session = AudioSession::start(options, Default::default(), true, clock.clone(), move |p| {
        if p.track_index == 0 {
            sink.lock().unwrap().push(p.packet);
        }
    })
    .unwrap();
    let game = Tone::start(&me, 13000);
    let other = Tone::start(&me, 14000);
    let mut at = Vec::new();
    for pid in [0, game.0.id(), 0] {
        session.set_game(pid);
        std::thread::sleep(Duration::from_millis(600));
        let from = clock.engine_now_us();
        std::thread::sleep(Duration::from_millis(1500));
        at.push((from, clock.engine_now_us()));
    }
    drop((game, other));
    session.finish().unwrap();
    let packets = packets.lock().unwrap();
    let pcm = decode(&packets, &session.tracks().specs()[0].stream.as_ref().unwrap().extra_data);
    let levels: Vec<_> = at
        .into_iter()
        .map(|(from, to)| {
            let i = |us: i64| ((us - packets[0].pts_us) * 48 / 1000) as usize;
            let part = &pcm[i(from)..i(to).min(pcm.len())];
            (level(part, 13000), level(part, 14000))
        })
        .collect();
    println!("desktop, game, desktop (game / other program): {levels:.5?}");
    for desktop in [levels[0], levels[2]] {
        assert!(desktop.0 > 0.0005 && desktop.1 > 0.0005, "{levels:?}");
    }
    assert!(levels[1].0 > 0.0010 && levels[1].1 < 0.0001, "{levels:?}");
}
