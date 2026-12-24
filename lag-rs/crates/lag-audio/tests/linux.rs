//! Real captures on Linux, on a sound server of the test's own: its only outputs are null sinks, it has its own
//! socket and knows no sound card, so nothing is ever heard and nobody's microphone is recorded.
//! Skipped where PipeWire is not installed.
#![cfg(target_os = "linux")]
use lag_audio::{devices, sessions, AudioControls, AudioSource, AudioSourceOptions, PcmFormat};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

struct Server {
    folder: PathBuf,
    parts: Vec<Child>,
}
impl Server {
    fn command(folder: &Path, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env("XDG_RUNTIME_DIR", folder)
            .env("XDG_CONFIG_HOME", folder.join("config"))
            .env("XDG_STATE_HOME", folder.join("state"))
            .env("PULSE_SERVER", format!("unix:{}/pulse/native", folder.display()))
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "disabled:")
            .env_remove("PIPEWIRE_REMOTE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }
    fn start() -> Option<Self> {
        let folder = std::env::temp_dir().join(format!("lag-sound-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut s = Self { folder, parts: Vec::new() };
        for part in ["pipewire", "wireplumber", "pipewire-pulse"] {
            s.part(part)?;
        }
        s.wait_for_pulse();
        Some(s)
    }
    fn part(&mut self, name: &str) -> Option<()> {
        self.parts.push(Self::command(&self.folder, name).spawn().ok()?);
        let socket = match name {
            "pipewire" => "pipewire-0",
            "pipewire-pulse" => "pulse/native",
            _ => return Some(()),
        };
        until("a socket", || self.folder.join(socket).exists());
        Some(())
    }
    fn wait_for_pulse(&self) {
        until("the sound server", || self.pactl(&["info"]));
    }
    fn pactl(&self, args: &[&str]) -> bool {
        Self::command(&self.folder, "pactl").args(args).status().is_ok_and(|s| s.success())
    }
    fn null_sink(&self, name: &str) {
        let (sink, title) = (format!("sink_name={name}"), format!("sink_properties=device.description={name}"));
        assert!(self.pactl(&["load-module", "module-null-sink", &sink, &title]));
    }
    /// A microphone that hears what is played on the null sink `voice`.
    fn microphone(&self, name: &str, voice: &str) {
        self.null_sink(voice);
        let (source, master) = (format!("source_name={name}"), format!("master={voice}.monitor"));
        let title = format!("source_properties=device.description={name}");
        assert!(self.pactl(&["load-module", "module-remap-source", &source, &master, &title]));
    }
    /// A program that plays the same value over and over: which program is heard is read from the sum.
    /// `streams` of them, started by a shell as a launcher starts a game.
    fn play(&self, value: f32, streams: usize, sink: Option<&str>) -> Program {
        let one = "pacat --raw --format=float32le --rate=48000 --channels=2 --latency-msec=30";
        let one = sink.map_or(one.to_owned(), |s| format!("{one} --device={s}"));
        let feed = format!("{}/feed-{}", self.folder.display(), NEXT.fetch_add(1, Ordering::Relaxed));
        std::fs::File::create(&feed).unwrap().write_all(&value.to_le_bytes().repeat(48_000 * 2 * 40)).unwrap();
        let script = format!("for i in $(seq {streams}); do {one} < {feed} & done; wait");
        use std::os::unix::process::CommandExt;
        Program(Self::command(&self.folder, "sh").args(["-c", &script]).process_group(0).spawn().unwrap())
    }
}
static NEXT: AtomicU32 = AtomicU32::new(0);
impl Drop for Server {
    fn drop(&mut self) {
        for mut part in self.parts.drain(..).rev() {
            let _ = part.kill();
            let _ = part.wait();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
struct Program(Child);
impl Program {
    fn pid(&self) -> u32 {
        self.0.id()
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        // the shell and what it started: its own group
        let _ = Command::new("kill").args(["-9", "--", &format!("-{}", self.pid())]).status();
        let _ = self.0.wait();
    }
}
fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// The last value a track heard.
#[derive(Clone, Default)]
struct Ear(Arc<(AtomicU32, AtomicUsize, Mutex<Option<PcmFormat>>)>);
impl Ear {
    fn callback(&self) -> impl Fn(&[u8], PcmFormat) + Send + Sync + 'static {
        let me = self.clone();
        move |b, f| {
            if let Some(last) = b.as_chunks::<4>().0.last() {
                me.0 .0.store(f32::from_le_bytes(*last).to_bits(), Ordering::Relaxed);
            }
            me.0 .1.fetch_add(b.len() / f.block_align(), Ordering::Relaxed);
            *me.0 .2.lock().unwrap() = Some(f);
        }
    }
    fn value(&self) -> f32 {
        f32::from_bits(self.0 .0.load(Ordering::Relaxed))
    }
    fn frames(&self) -> usize {
        self.0 .1.load(Ordering::Relaxed)
    }
    fn hears(&self, value: f32) {
        // for a while without a break, not in passing
        let mut since = Instant::now();
        until(&format!("{value}, heard {}", self.value()), || {
            if (self.value() - value).abs() > 0.01 {
                since = Instant::now();
            }
            since.elapsed() > Duration::from_millis(200)
        });
    }
}
fn quiet(options: AudioSourceOptions, game: &Ear, mic: &Ear) -> AudioSource {
    let controls = Arc::new(AudioControls::default());
    controls.set_input_gate(false, 0.);
    AudioSource::start_with_controls(options, controls, Arc::new(game.callback()), Arc::new(mic.callback())).unwrap()
}

#[test]
fn programs_microphones_and_the_whole_pc_are_heard() {
    let Some(mut server) = Server::start() else {
        eprintln!("PipeWire is not installed: skipped");
        return;
    };
    // SAFETY: the only test of this program, before any other thread of it reads the environment.
    unsafe { std::env::set_var("PULSE_SERVER", format!("unix:{}/pulse/native", server.folder.display())) };
    let changes = Arc::new(AtomicU32::new(0));
    let seen = changes.clone();
    let watcher = devices::AudioDeviceWatcher::new(move || {
        let _ = seen.fetch_add(1, Ordering::Relaxed);
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));

    server.null_sink("speakers");
    server.microphone("headset", "voice1");
    server.microphone("desk", "voice2");
    assert!(server.pactl(&["set-default-sink", "speakers"]) && server.pactl(&["set-default-source", "headset"]));
    until("news of the devices", || changes.load(Ordering::Relaxed) > 0);
    let all = devices::enumerate_devices().unwrap();
    let names = |capture| all.iter().filter(|d| d.is_capture == capture).map(|d| d.id.as_str()).collect::<Vec<_>>();
    assert!(["speakers", "voice1", "voice2"].iter().all(|n| names(false).contains(n)), "{all:?}");
    assert_eq!(names(true).len(), 2, "a monitor is no microphone: {all:?}");

    let _talk1 = server.play(0.125, 1, Some("voice1"));
    let _talk2 = server.play(0.375, 1, Some("voice2"));
    let game = server.play(0.25, 1, None);
    let other = server.play(0.5, 1, None);

    // everything the PC plays, and the microphone moved over while it records
    {
        let (pc, mic) = (Ear::default(), Ear::default());
        let mut source = quiet(AudioSourceOptions::default(), &pc, &mic);
        pc.hears(0.75);
        mic.hears(0.125);
        assert_eq!(source.game_format(), PcmFormat::SYSTEM);
        source.set_devices(Some("desk".into()), Some("voice1".into()));
        mic.hears(0.375);
        pc.hears(0.125);
        source.set_devices(Some(String::new()), None);
        pc.hears(0.75);
        source.set_devices(Some("not there".into()), None);
        mic.hears(0.125); // the default instead
        source.stop();
        let frames = (pc.frames(), mic.frames());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!((pc.frames(), mic.frames()), frames, "stopped is stopped");
    }

    // one game only, also after it was started again and with several streams of its own
    let options = AudioSourceOptions {
        by_target: true,
        system_enabled: false,
        game_pid: game.pid(),
        microphone_id: Some(String::new()),
        ..Default::default()
    };
    let (sound, mic) = (Ear::default(), Ear::default());
    let source = quiet(options.clone(), &sound, &mic);
    sound.hears(0.25);
    drop(game);
    sound.hears(0.);
    let game = server.play(0.25, 3, None);
    source.set_game(game.pid());
    sound.hears(0.75);
    source.set_game(0);
    sound.hears(0.);
    source.set_game(other.pid());
    sound.hears(0.5);
    assert_eq!(mic.frames(), 0);
    drop(source);

    let apps = sessions::get_active_audio_apps();
    assert!(apps.iter().any(|a| a.exe_name == "pacat"), "{apps:?}");
    assert!(sessions::find_process("PACAT.exe").is_some());

    // the sound server is restarted while the PC's sound is recorded
    let (pc, mic) = (Ear::default(), Ear::default());
    let _source = quiet(AudioSourceOptions { microphone_id: Some(String::new()), ..Default::default() }, &pc, &mic);
    pc.hears(1.25);
    let mut pulse = server.parts.pop().unwrap();
    pulse.kill().unwrap();
    pulse.wait().unwrap();
    std::fs::remove_file(server.folder.join("pulse/native")).unwrap();
    server.part("pipewire-pulse").unwrap();
    server.wait_for_pulse();
    server.null_sink("speakers");
    server.pactl(&["set-default-sink", "speakers"]);
    let _again = server.play(0.0625, 1, None);
    pc.hears(0.0625);
    drop(watcher);
}
