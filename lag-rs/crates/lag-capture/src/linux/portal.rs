//! The desktop's portals (GNOME, KDE, Hyprland, Sway alike): what a program asks the desktop for, and the user allows.
//! `Portal` is any of them (files, hotkeys, screenshots: lag-app); `Permission` is the one to record the screen: the
//! desktop shows the question and the user picks the screen there. The answer is kept as a token, so the next start
//! asks nothing.
use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
        Arc, Mutex,
    },
    time::Duration,
};
use zbus::{
    blocking::{Connection, MessageIterator},
    message::{Message, Type},
    zvariant::{self, OwnedObjectPath, OwnedValue, Value},
    MatchRule,
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const SCREEN_CAST: &str = "org.freedesktop.portal.ScreenCast";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The user said no (or Lag stopped waiting): do not ask again by itself.
    Refused,
    Failed(String),
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str("the permission was not given"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}
impl From<zbus::Error> for Refusal {
    fn from(e: zbus::Error) -> Self {
        Self::Failed(format!("the desktop's portal: {e}"))
    }
}
impl From<zvariant::Error> for Refusal {
    fn from(e: zvariant::Error) -> Self {
        Self::Failed(format!("the desktop's portal answered oddly: {e}"))
    }
}

/// A permission in use. The desktop shows "the screen is being recorded" until it is dropped.
pub struct Permission {
    portal: Portal,
    session: OwnedObjectPath,
    ended: Arc<AtomicBool>,
    /// The screens the user picked; one, unless several were asked for.
    pub screens: Vec<Shared>,
}
/// A screen as the desktop describes it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shared {
    /// PipeWire's number of it.
    pub node: u32,
    /// Where it stands and its size, in the desktop's own units (a scaled screen has more pixels than that). Some
    /// desktops do not say.
    pub position: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
}
impl Shared {
    fn new((node, about): &(u32, HashMap<String, OwnedValue>)) -> Self {
        let pair = |name: &str| about.get(name).and_then(|v| v.try_clone().ok()).and_then(|v| <(i32, i32)>::try_from(v).ok());
        Self { node: *node, position: pair("position"), size: pair("size") }
    }
}
pub type Options<'a> = HashMap<&'a str, Value<'a>>;
pub type Results = HashMap<String, OwnedValue>;
/// What a request ended with: which one, the code, the results.
type Response = (OwnedObjectPath, u32, Results);

/// Where the desktop's token is kept: state, not a setting, and useless to anybody else. The answer for one screen and
/// the one for several are two answers.
fn token_file(several: bool) -> Option<PathBuf> {
    let absolute = |v: &str| std::env::var_os(v).map(PathBuf::from).filter(|p| p.is_absolute());
    let state = absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?;
    Some(state.join("lag").join(if several { "screens-permission" } else { "screen-permission" }))
}
/// The next start asks again: for another screen.
pub fn forget() {
    for file in [token_file(false), token_file(true)].into_iter().flatten() {
        let _ = std::fs::remove_file(file);
    }
}
fn remember(token: &str, several: bool) {
    let Some(file) = token_file(several) else { return };
    let kept = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, token));
    if let Err(e) = kept {
        log::info!("[portal] the permission is for this time only: {e}");
    }
}

/// The name of the installed program (`<this>.desktop`): portals and Wayland know Lag by it.
pub const APP_ID: &str = "io.github.shkbb.Lag";
/// The same for Lag in the terminal, where it is the only one installed.
pub const CLI_APP_ID: &str = "io.github.shkbb.LagCli";
static IN_TERMINAL: AtomicBool = AtomicBool::new(false);
/// Before the first portal is opened.
pub fn in_terminal() {
    IN_TERMINAL.store(true, Ordering::Release);
}
/// With both installed the two are one for the desktop: KDE gives a hotkey to one program only, and nobody has to
/// answer the same questions twice.
fn app_id() -> &'static str {
    let home = std::env::var("XDG_DATA_HOME").ok().filter(|d| !d.is_empty());
    let home = home.or_else(|| Some(std::env::var("HOME").ok()? + "/.local/share")).unwrap_or_default();
    let shared = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
    let shared = shared.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    app_id_in(IN_TERMINAL.load(Ordering::Acquire), &format!("{home}:{shared}"))
}
fn app_id_in(terminal: bool, data_dirs: &str) -> &'static str {
    let window = format!("applications/{APP_ID}.desktop");
    if terminal && !data_dirs.split(':').any(|d| !d.is_empty() && std::path::Path::new(d).join(&window).exists()) {
        CLI_APP_ID
    } else {
        APP_ID
    }
}

/// The window the desktop's questions belong to, as portals name one ("" = none): they open above it.
static PARENT: Mutex<String> = Mutex::new(String::new());
pub fn set_parent(window: String) {
    *PARENT.lock().unwrap_or_else(|e| e.into_inner()) = window;
}
pub fn parent() -> String {
    PARENT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
/// Lag is starting and its window is on the way: a question before it would end up behind it.
static WINDOW_COMES: AtomicBool = AtomicBool::new(false);
pub fn window_comes() {
    WINDOW_COMES.store(true, Ordering::Release);
}
/// `wanted` false ends the wait.
pub fn wait_for_window(wanted: &dyn Fn() -> bool) {
    let since = std::time::Instant::now();
    while WINDOW_COMES.load(Ordering::Acquire) && parent().is_empty() && wanted() {
        if since.elapsed() > Duration::from_secs(10) {
            WINDOW_COMES.store(false, Ordering::Release);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One portal of the desktop, on a connection of its own.
pub struct Portal {
    connection: Connection,
    interface: &'static str,
    /// One question at a time.
    responses: Mutex<Receiver<Response>>,
}
impl Portal {
    /// `signal` gets every signal that answers no request (a hotkey pressed, a session closed), on a thread of its
    /// own; `None` once the connection is gone.
    pub fn open(
        interface: &'static str,
        signal: impl FnMut(Option<&Message>) + Send + 'static,
    ) -> Result<Self, Refusal> {
        let connection = Connection::session()?;
        let responses = listen(&connection, signal)?;
        let it = Self { connection, interface, responses: Mutex::new(responses) };
        it.register();
        Ok(it)
    }
    pub fn call<R>(&self, method: &str, body: &(impl serde::Serialize + zvariant::DynamicType)) -> Result<R, Refusal>
    where
        R: serde::de::DeserializeOwned + zvariant::Type,
    {
        let answer = self.connection.call_method(Some(PORTAL), PATH, Some(self.interface), method, body)?;
        Ok(answer.body().deserialize()?)
    }
    /// Tells the desktop which installed program asks: it names it in its questions and needs it for hotkeys. The
    /// first call on a connection. Older desktops do not know it and find out by themselves.
    fn register(&self) {
        const REGISTRY: &str = "org.freedesktop.host.portal.Registry";
        let id = app_id();
        let body = (id, Options::new());
        if let Err(e) = self.connection.call_method(Some(PORTAL), PATH, Some(REGISTRY), "Register", &body) {
            log::debug!("[portal] not registered as {id}: {e}");
        }
    }
    pub fn property(&self, name: &str) -> Option<u32> {
        let get = "org.freedesktop.DBus.Properties";
        let answer = self.connection.call_method(Some(PORTAL), PATH, Some(get), "Get", &(self.interface, name)).ok()?;
        answer.body().deserialize::<OwnedValue>().ok()?.downcast_ref().ok()
    }
    /// A method that asks the user. `body` puts the options (they carry the request's own name) where the method
    /// wants them. Waits for the answer as long as `wanted`: the user may take their time.
    pub fn request<'a, B>(
        &self,
        method: &str,
        mut options: Options<'a>,
        wanted: &dyn Fn() -> bool,
        body: impl FnOnce(Options<'a>) -> B,
    ) -> Result<Results, Refusal>
    where
        B: serde::Serialize + zvariant::DynamicType,
    {
        let responses = self.responses.lock().unwrap_or_else(|e| e.into_inner());
        options.insert("handle_token", Value::from(name()));
        let request: OwnedObjectPath = self.call(method, &body(options))?;
        loop {
            match responses.recv_timeout(Duration::from_millis(200)) {
                Ok((of, code, results)) if of == request => {
                    return match code {
                        0 => Ok(results),
                        1 => Err(Refusal::Refused),
                        _ => Err(Refusal::Failed("the desktop ended the request".into())),
                    }
                }
                Err(RecvTimeoutError::Timeout) if !wanted() => {
                    let _ = self.connection.call_method(Some(PORTAL), &request, Some(REQUEST), "Close", &());
                    return Err(Refusal::Refused);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Refusal::Failed("the desktop's portal went away".into()))
                }
                _ => {}
            }
        }
    }
    /// A session: what was allowed holds until it is closed.
    pub fn session(&self, wanted: &dyn Fn() -> bool) -> Result<OwnedObjectPath, Refusal> {
        let options = Options::from([("session_handle_token", Value::from(name()))]);
        let made = self.request("CreateSession", options, wanted, |o| (o,))?;
        let session = made.get("session_handle").and_then(|v| v.downcast_ref::<String>().ok());
        let session = session.and_then(|s| OwnedObjectPath::try_from(s).ok());
        session.ok_or_else(|| Refusal::Failed("the portal opened no session".into()))
    }
    pub fn close_session(&self, session: &OwnedObjectPath) {
        let _ = self.connection.call_method(Some(PORTAL), session, Some(SESSION), "Close", &());
    }
}
impl Drop for Portal {
    fn drop(&mut self) {
        // ends the listening thread too
        let _ = self.connection.clone().close();
    }
}
fn name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("lag{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}
/// Reads the portal's signals on a thread of its own, until the connection closes.
fn listen(
    connection: &Connection,
    mut signal: impl FnMut(Option<&Message>) + Send + 'static,
) -> Result<Receiver<Response>, Refusal> {
    // from the portal only: KDE's half behind it tells everybody the same thing once more
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(PORTAL)?.path_namespace(PATH)?.build();
    let signals = MessageIterator::for_match_rule(rule, connection, Some(64))?;
    let (send, responses) = std::sync::mpsc::channel();
    let read = move || {
        for message in signals.flatten() {
            let head = message.header();
            if head.interface().is_some_and(|i| i.as_str() == REQUEST) {
                let Some(path) = head.path() else { continue };
                if let Ok((code, results)) = message.body().deserialize::<(u32, Results)>() {
                    let _ = send.send((path.to_owned().into(), code, results));
                }
            } else {
                signal(Some(&message));
            }
        }
        signal(None);
    };
    let started = std::thread::Builder::new().name("LagPortal".into()).spawn(read);
    started.map(|_| responses).map_err(|e| Refusal::Failed(e.to_string()))
}

impl Permission {
    /// Asks the desktop for a screen, or for `several` of them. Waits for the user where the desktop shows its question, as long as `wanted`.
    pub fn ask(cursor: bool, several: bool, wanted: &dyn Fn() -> bool) -> Result<Self, Refusal> {
        wait_for_window(wanted);
        let ended = Arc::new(AtomicBool::new(false));
        let over = ended.clone();
        let portal = Portal::open(SCREEN_CAST, move |signal| {
            let closed = signal.is_none_or(|m| m.header().interface().is_some_and(|i| i.as_str() == SESSION));
            if closed && !over.swap(true, Ordering::AcqRel) && signal.is_some() {
                log::info!("[portal] the desktop ended the recording permission.");
            }
        })?;
        let session = portal.session(wanted)?;
        // closes the session on every way out from here
        let mut it = Self { portal, session, ended, screens: Vec::new() };

        const MONITOR: u32 = 1;
        const UNTIL_REVOKED: u32 = 2;
        const HIDDEN: u32 = 1;
        const IN_THE_PICTURE: u32 = 2;
        let version = it.portal.property("version").unwrap_or(1);
        let mut options = Options::from([("types", Value::from(MONITOR)), ("multiple", Value::from(several))]);
        let pointer = if cursor { IN_THE_PICTURE } else { HIDDEN };
        if version >= 2 && it.portal.property("AvailableCursorModes").unwrap_or(0) & pointer != 0 {
            options.insert("cursor_mode", Value::from(pointer));
        }
        let kept = token_file(several).and_then(|f| std::fs::read_to_string(f).ok()).filter(|t| !t.is_empty());
        if version >= 4 {
            options.insert("persist_mode", Value::from(UNTIL_REVOKED));
            options.extend(kept.map(|t| ("restore_token", Value::from(t))));
        }
        it.portal.request("SelectSources", options, wanted, |o| (&it.session, o))?;
        let started = it.portal.request("Start", Options::new(), wanted, |o| (&it.session, parent(), o))?;
        // each token works once: the new one replaces it
        if let Some(token) = started.get("restore_token").and_then(|v| v.downcast_ref::<String>().ok()) {
            remember(&token, several);
        }
        let streams = started.get("streams").and_then(|v| v.try_clone().ok());
        let streams = streams.and_then(|v| Vec::<(u32, HashMap<String, OwnedValue>)>::try_from(v).ok());
        it.screens = streams.unwrap_or_default().iter().map(Shared::new).collect();
        it.screens.truncate(if several { usize::MAX } else { 1 });
        if it.screens.is_empty() {
            return Err(Refusal::Failed("the desktop gave no screen".into()));
        }
        Ok(it)
    }
    /// A connection to PipeWire that sees this screen and nothing else.
    pub fn pipewire(&self) -> Result<OwnedFd, Refusal> {
        let body = (&self.session, Options::new());
        Ok(self.portal.call::<zvariant::OwnedFd>("OpenPipeWireRemote", &body)?.into())
    }
    /// The user can end the recording from the desktop's own indicator.
    pub fn is_valid(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }
}
impl Drop for Permission {
    fn drop(&mut self) {
        self.portal.close_session(&self.session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_terminal_uses_the_windows_name_where_both_are_installed() {
        let dir = std::env::temp_dir().join(format!("lag-app-id-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("applications")).unwrap();
        let dirs = format!("/nowhere::{}", dir.display());
        assert_eq!(app_id_in(true, &dirs), CLI_APP_ID);
        assert_eq!(app_id_in(false, &dirs), APP_ID);
        std::fs::write(dir.join(format!("applications/{APP_ID}.desktop")), "").unwrap();
        assert_eq!(app_id_in(true, &dirs), APP_ID);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
