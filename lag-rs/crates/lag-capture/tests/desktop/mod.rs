//! A desktop of the test's own for the recording tests: a D-Bus, a PipeWire with a silent output, a portal that this
//! file plays itself, and test pictures in the place of screens. Nothing of the user's session is touched, no question
//! appears and nothing is heard.
#![allow(dead_code)] // each test uses its own part
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zbus::{
    blocking::Connection,
    interface,
    zvariant::{self, OwnedObjectPath, OwnedValue, Value},
};

const PATH: &str = "/org/freedesktop/portal/desktop";
pub type Options = HashMap<String, OwnedValue>;

pub struct Desktop {
    pub folder: PathBuf,
    parts: Vec<Child>,
    bus: String,
}
impl Desktop {
    pub fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env("XDG_RUNTIME_DIR", &self.folder)
            .env("XDG_CONFIG_HOME", self.folder.join("config"))
            .env("XDG_STATE_HOME", self.folder.join("state"))
            .env("PULSE_SERVER", self.sound())
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "disabled:")
            .env_remove("PIPEWIRE_REMOTE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }
    pub fn start() -> Option<Self> {
        let folder = std::env::temp_dir().join(format!("lag-screen-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut it = Self { folder, parts: Vec::new(), bus: String::new() };
        let bus = ["--session", "--nofork", "--print-address=1", "--address=unix:tmpdir=/tmp"];
        let mut bus = it.command("dbus-daemon", &bus).stdout(Stdio::piped()).spawn().ok()?;
        let mut line = String::new();
        BufReader::new(bus.stdout.take()?).read_line(&mut line).ok()?;
        it.bus = line.trim().to_owned();
        it.parts.push(bus);
        for part in ["pipewire", "wireplumber"] {
            let started = it.command(part, &[]).spawn().ok()?;
            it.parts.push(started);
            until("PipeWire", || it.folder.join("pipewire-0").exists());
        }
        Some(it)
    }
    fn sound(&self) -> String {
        format!("unix:{}/pulse/native", self.folder.display())
    }
    /// A sound card that leads nowhere, and a program that plays a tone on it.
    pub fn play(&mut self) -> Option<()> {
        let server = self.command("pipewire-pulse", &[]).spawn().ok()?;
        self.parts.push(server);
        let sink = ["load-module", "module-null-sink", "sink_name=nowhere"];
        let ok = |args: &[&str]| self.command("pactl", args).status().is_ok_and(|s| s.success());
        until("the sound server", || ok(&["info"]));
        assert!(ok(&sink) && ok(&["set-default-sink", "nowhere"]));
        let feed = self.folder.join("tone");
        let wave = |i: u32| (0.25 * (i as f32 * 0.05).sin()).to_le_bytes().repeat(2);
        std::fs::write(&feed, (0..48_000 * 60).flat_map(wave).collect::<Vec<u8>>()).unwrap();
        let tone = ["--raw", "--format=float32le", "--rate=48000", "--channels=2", "--device=nowhere"];
        let tone = self.command("pacat", &tone).stdin(std::fs::File::open(feed).ok()?).spawn().ok()?;
        self.parts.push(tone);
        Some(())
    }
    /// From here on this program lives on the test's desktop.
    /// # Safety
    /// Before any other thread of the program reads the environment.
    pub unsafe fn move_in(&self) {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &self.bus);
        std::env::set_var("PULSE_SERVER", self.sound());
        std::env::set_var("XDG_STATE_HOME", self.folder.join("state"));
    }
    /// A desktop of one colour; its number in PipeWire.
    pub fn show(&mut self, name: &str, colour: &str, size: (u32, u32)) -> Option<u32> {
        let colour = format!("foreground-color={colour}");
        let caps = format!("video/x-raw,format=BGRx,width={},height={},framerate=60/1", size.0, size.1);
        let props = format!("stream-properties=p,media.class=Video/Source,node.name={name}");
        let args = [
            "videotestsrc",
            "is-live=true",
            "pattern=solid-color",
            &colour,
            "!",
            &caps,
            "!",
            "pipewiresink",
            "mode=provide",
            &props,
        ];
        let picture = self.command("gst-launch-1.0", &args).spawn().ok()?;
        self.parts.push(picture);
        let mut found = None;
        until("the picture", || {
            let list = self.command("pw-cli", &["ls", "Node"]).stdout(Stdio::piped()).output().unwrap();
            let list = String::from_utf8_lossy(&list.stdout).into_owned();
            let mut id = None;
            for line in list.lines().map(str::trim) {
                if let Some(rest) = line.strip_prefix("id ") {
                    id = rest.split(',').next().and_then(|n| n.parse().ok());
                } else if line == format!("node.name = \"{name}\"") {
                    found = id;
                }
            }
            found.is_some()
        });
        found
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        for mut part in self.parts.drain(..).rev() {
            let _ = part.kill();
            let _ = part.wait();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
pub fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum User {
    Agrees,
    SaysNo,
    IsAway,
}
pub struct State {
    pub user: User,
    pub node: u32,
    /// Several screens instead: number, position, size.
    pub more: Vec<(u32, (i32, i32), (i32, i32))>,
    /// What Lag asked for, call by call.
    pub asked: Vec<(&'static str, Options)>,
    pub closed: Vec<String>,
    pub session: String,
}
/// The portal on the test's bus.
pub struct Portal {
    pub state: Arc<Mutex<State>>,
    pub bus: Connection,
}
impl Portal {
    /// After `Desktop::move_in`; it gives the screen `node`.
    pub fn open(desktop: &Desktop, node: u32) -> Self {
        let state = State { user: User::Agrees, node, more: Vec::new(), asked: Vec::new(), closed: Vec::new(), session: String::new() };
        let state = Arc::new(Mutex::new(state));
        let object = Object { state: state.clone(), folder: desktop.folder.clone() };
        let bus = zbus::blocking::connection::Builder::session().unwrap();
        let bus = bus.serve_at(PATH, object).unwrap().name("org.freedesktop.portal.Desktop").unwrap().build().unwrap();
        let (closing, listening) = (Closing(state.clone()), bus.clone());
        std::thread::spawn(move || closing.run(listening));
        Self { state, bus }
    }
    /// The user presses "stop sharing" in the desktop's own indicator.
    pub fn take_back(&self) {
        let session = self.state.lock().unwrap().session.clone();
        let interface = "org.freedesktop.portal.Session";
        self.bus.emit_signal(None::<&str>, session.as_str(), interface, "Closed", &(Options::new(),)).unwrap();
    }
    pub fn times_asked(&self) -> usize {
        self.state.lock().unwrap().asked.iter().filter(|a| a.0 == "Start").count()
    }
}
#[derive(Clone)]
struct Object {
    state: Arc<Mutex<State>>,
    folder: PathBuf,
}
impl Object {
    /// The answer comes as a signal, a moment after the call has returned.
    fn answer(
        &self,
        what: &'static str,
        h: zbus::message::Header,
        c: &zbus::Connection,
        o: Options,
        r: Options,
    ) -> OwnedObjectPath {
        let token: String = o["handle_token"].downcast_ref().unwrap();
        let sender = h.sender().unwrap().trim_start_matches(':').replace('.', "_");
        let path = OwnedObjectPath::try_from(format!("{PATH}/request/{sender}/{token}")).unwrap();
        let mut state = self.state.lock().unwrap();
        state.asked.push((what, o));
        let user = if what == "Start" { state.user } else { User::Agrees };
        let (connection, to, at) = (Connection::from(c.clone()), h.sender().unwrap().to_owned(), path.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let (code, results) = match user {
                User::Agrees => (0u32, r),
                User::SaysNo => (1, Options::new()),
                User::IsAway => return,
            };
            let request = "org.freedesktop.portal.Request";
            connection.emit_signal(Some(to), &at, request, "Response", &(code, results)).unwrap();
        });
        path
    }
}
fn owned(v: Value) -> OwnedValue {
    v.try_to_owned().unwrap()
}
#[interface(name = "org.freedesktop.portal.ScreenCast")]
impl Object {
    fn create_session(
        &self,
        options: Options,
        #[zbus(header)] h: zbus::message::Header<'_>,
        #[zbus(connection)] c: &zbus::Connection,
    ) -> OwnedObjectPath {
        let token: String = options["session_handle_token"].downcast_ref().unwrap();
        let session = format!("{PATH}/session/x/{token}");
        self.state.lock().unwrap().session = session.clone();
        self.answer("CreateSession", h, c, options, HashMap::from([("session_handle".into(), owned(session.into()))]))
    }
    fn select_sources(
        &self,
        session: OwnedObjectPath,
        options: Options,
        #[zbus(header)] h: zbus::message::Header<'_>,
        #[zbus(connection)] c: &zbus::Connection,
    ) -> OwnedObjectPath {
        assert_eq!(session.as_str(), self.state.lock().unwrap().session);
        self.answer("SelectSources", h, c, options, Options::new())
    }
    fn start(
        &self,
        _session: OwnedObjectPath,
        _window: String,
        options: Options,
        #[zbus(header)] h: zbus::message::Header<'_>,
        #[zbus(connection)] c: &zbus::Connection,
    ) -> OwnedObjectPath {
        let (node, more, n) = {
            let state = self.state.lock().unwrap();
            (state.node, state.more.clone(), state.asked.iter().filter(|a| a.0 == "Start").count())
        };
        let mut streams = vec![(node, HashMap::<String, Value>::from([("size".into(), (1i32, 1i32).into())]))];
        if !more.is_empty() {
            let about = |(node, at, size): (u32, (i32, i32), (i32, i32))| {
                (node, HashMap::from([("position".into(), at.into()), ("size".into(), size.into())]))
            };
            streams = more.into_iter().map(about).collect();
        }
        let results =
            [("streams".into(), owned(streams.into())), ("restore_token".into(), owned(format!("token-{n}").into()))];
        self.answer("Start", h, c, options, HashMap::from(results))
    }
    fn open_pipe_wire_remote(&self, _session: OwnedObjectPath, _options: Options) -> zvariant::OwnedFd {
        OwnedFd::from(UnixStream::connect(self.folder.join("pipewire-0")).unwrap()).into()
    }
    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        7
    }
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}
/// `Close` of any session or request.
struct Closing(Arc<Mutex<State>>);
impl Closing {
    fn run(self, bus: Connection) {
        for message in zbus::blocking::MessageIterator::from(bus).flatten() {
            let head = message.header();
            if head.member().is_some_and(|m| m == "Close") {
                self.0.lock().unwrap().closed.push(head.path().unwrap().to_string());
            }
        }
    }
}
