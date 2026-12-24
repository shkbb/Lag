//! `system.rs` on Linux: the desktop's portals, D-Bus services and the freedesktop conventions.
use super::FileQuestion;
use lag_capture::linux::portal::{self, Options, Portal, Refusal};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::Write,
    os::{
        fd::AsRawFd,
        unix::{ffi::*, fs::*, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};
use zbus::zvariant::Value;

pub use lag_capture::linux::portal::APP_ID;
pub use lag_core::hardware::sandboxed;

/// Windows are measured in the desktop's own units: only the monitors' places have to be asked for.
pub fn prepare() {
    lag_capture::linux::monitors::install();
}
/// The kernel's timers are precise already.
pub fn raise_timer_resolution() {}
/// Ends this process without running destructors, like on Windows: teardown has been done in order already.
pub fn end_process() -> ! {
    // SAFETY: ends the process.
    unsafe { libc::_exit(0) }
}

/// The folder for what lives as long as the login. In a sandbox every start of Lag has another one, except for this
/// one folder that they share.
pub fn runtime_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(if sandboxed() { dir.join("app").join(APP_ID) } else { dir })
}

/// Holds the lock for the process lifetime; the system lets go of it however the process ends.
pub struct SingleInstance(#[allow(dead_code)] File);
pub fn acquire_single_instance() -> Option<SingleInstance> {
    lock(&runtime_dir().or_else(lag_core::hardware::config_dir)?.join("lag.lock"))
}
fn lock(path: &Path) -> Option<SingleInstance> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path).ok()?;
    // SAFETY: an open descriptor. Rust opens files close-on-exec: no child keeps the lock.
    (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(SingleInstance(file))
}
/// Running, not only waiting to be collected by its parent.
pub fn process_alive(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // "123 (any (name)) S ..."
    stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with(['Z', 'X']))
}
/// Ends another process of Lag's own (the old preview of a theme) at once.
pub fn end_other(pid: u32) {
    let program = |pid: &str| std::fs::read_link(format!("/proc/{pid}/exe")).ok();
    // the number may belong to another program by now
    if program(&pid.to_string()).is_some_and(|p| Some(p) == program("self")) {
        // SAFETY: a signal to a process of this very program.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
}
/// `Lag --default-theme`: Lag's own interface for this run (a theme that hides everything). No program is told
/// here which keys are held before it has a window.
pub fn safe_start() -> bool {
    std::env::args().any(|a| a == "--default-theme")
}
/// The few failures Lag cannot start without (no window of its own exists yet): on the terminal and as a
/// notification of the desktop.
pub fn fatal_message(text: &str) {
    eprintln!("Lag: {text}");
    if let Err(e) = notify("Lag", text) {
        log::info!("[System] no notification: {e}");
    }
}
fn notify(title: &str, text: &str) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let hints = Options::from([("urgency", Value::from(2u8))]);
    let body = ("Lag", 0u32, "lag", title, text, Vec::<&str>::new(), hints, 0i32);
    let service = "org.freedesktop.Notifications";
    bus.call_method(Some(service), "/org/freedesktop/Notifications", Some(service), "Notify", &body)?;
    Ok(())
}
/// The desktop places new windows itself (a dialog-like one in the middle).
pub fn splash_position(_width: f32, _height: f32) -> Option<(i32, i32)> {
    None
}

/// Lag's own FFmpeg: its programs do not find the libraries they came with by themselves. Those are in `lib` next to
/// `bin`, or, in the package, in Lag's own `lib` (one copy for both).
fn own_libraries(program: &Path) -> Option<PathBuf> {
    let home = program.parent().filter(|bin| bin.ends_with("bin"))?.parent()?;
    let places = [Some(home.join("lib")), home.parent().map(|lag| lag.join("lib"))];
    places.into_iter().flatten().find(|lib| lib.join("libavcodec.so.61").exists())
}
pub(super) fn make_quiet(command: &mut Command, background: bool) {
    if let Some(lib) = own_libraries(Path::new(command.get_program())) {
        command.env("LD_LIBRARY_PATH", lib);
    }
    if background {
        // SAFETY: only a system call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::nice(10);
                Ok(())
            });
        }
    }
}

/// The file manager opens the folder with the file selected.
pub fn show_in_folder(file: &Path) {
    let file = file.to_path_buf();
    // the file manager may have to start first
    std::thread::spawn(move || {
        if let Err(e) = select_in_file_manager(&file) {
            log::debug!("[System] no file manager to select the file in: {e}");
            if let Some(dir) = file.parent() {
                open_folder(dir);
            }
        }
    });
}
fn select_in_file_manager(file: &Path) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let service = "org.freedesktop.FileManager1";
    let body = (vec![to_uri(file)], "");
    bus.call_method(Some(service), "/org/freedesktop/FileManager1", Some(service), "ShowItems", &body)?;
    Ok(())
}
pub fn open_folder(dir: &Path) {
    let started = Command::new("xdg-open")
        .arg(std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        // waited for, so it never stays behind as a zombie
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => log::debug!("Failed to open folder: xdg-open: {e}"),
    }
}

/// Letters, digits and what a path may show as it is; everything else as %XX.
fn percent(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
fn to_uri(path: &Path) -> String {
    format!("file://{}", percent(path))
}
pub fn from_uri(uri: &str) -> Option<PathBuf> {
    // file:///path or file://host/path
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = rest[rest.find('/')?..].bytes();
    let mut path = Vec::new();
    while let Some(b) = bytes.next() {
        path.push(if b == b'%' {
            let digits = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            b
        });
    }
    Some(PathBuf::from(OsString::from_vec(path)))
}

/// The desktop's trash: the user's own one, or the one of the disk the file is on.
pub fn to_recycle_bin(path: &Path) -> Result<(), String> {
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    if sandboxed() {
        return trash_by_portal(&path).map_err(|e| format!("{} ({e})", path.display()));
    }
    let home = lag_core::hardware::local_appdata().ok_or("no home folder")?.join("Trash");
    // SAFETY: asks who runs this process.
    let user = unsafe { libc::getuid() };
    trash(&path, &home, user).map_err(|e| format!("{} ({e})", path.display()))
}
/// The trash of the desktop is out of a sandbox's reach.
fn trash_by_portal(path: &Path) -> Result<(), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let portal = Portal::open("org.freedesktop.portal.Trash", |_| {}).map_err(|e| e.to_string())?;
    let done: u32 = portal.call("TrashFile", &zbus::zvariant::Fd::from(&file)).map_err(|e| e.to_string())?;
    (done == 1).then_some(()).ok_or_else(|| "the desktop did not take it".into())
}
fn trash(path: &Path, home: &Path, user: u32) -> std::io::Result<()> {
    let device = std::fs::symlink_metadata(path)?.dev();
    match put_in(home, path, path) {
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
        done => return done,
    }
    let on_it = |p: &&Path| std::fs::metadata(p).is_ok_and(|m| m.dev() == device);
    let top = path.ancestors().skip(1).take_while(on_it).last().unwrap_or(Path::new("/"));
    put_in(&top.join(format!(".Trash-{user}")), path, path.strip_prefix(top).unwrap_or(path))
}
/// `shown`: the path written down for the way back, from the top of the disk in a disk's own trash.
fn put_in(trash: &Path, path: &Path, shown: &Path) -> std::io::Result<()> {
    let make = |dir: PathBuf| std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map(|()| dir);
    let (files, info) = (make(trash.join("files"))?, make(trash.join("info"))?);
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let note = format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", percent(shown));
    for n in 1u32.. {
        let mut kept = name.to_owned();
        if n > 1 {
            kept.push(format!(".{n}"));
        }
        let mut file_name = kept.clone();
        file_name.push(".trashinfo");
        let file = info.join(file_name);
        // the note is what reserves the name
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file) {
            Ok(mut f) => {
                let target = files.join(&kept);
                let moved = if std::fs::symlink_metadata(&target).is_ok() {
                    Err(std::io::ErrorKind::AlreadyExists.into())
                } else {
                    f.write_all(note.as_bytes()).and_then(|()| std::fs::rename(path, target))
                };
                match moved {
                    Err(e) => {
                        let _ = std::fs::remove_file(&file);
                        if e.kind() != std::io::ErrorKind::AlreadyExists {
                            return Err(e);
                        }
                    }
                    Ok(()) => return Ok(()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!("names run out before numbers do")
}

/// When a clip was recorded. The time a file was made cannot be set here, and a clip that came back from the cloud
/// has to keep its date; Lag never writes into a finished clip, so the time of the last write says the same.
pub fn recorded_at(meta: &std::fs::Metadata) -> SystemTime {
    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)
}
pub fn set_recorded_at(file: &Path, when: SystemTime) -> std::io::Result<()> {
    File::options().write(true).open(file)?.set_modified(when)
}

/// "*.mp4;*.mkv" the way the portal wants it. Its patterns tell small letters from capitals, files' owners do not.
fn patterns(list: &str) -> Vec<(u32, String)> {
    let any_case = |p: &str| {
        let mut out = String::new();
        for c in p.chars() {
            if c.is_ascii_alphabetic() {
                out.extend(['[', c.to_ascii_lowercase(), c.to_ascii_uppercase(), ']']);
            } else {
                out.push(c);
            }
        }
        out
    };
    list.split(';').map(|p| (0, any_case(p.trim()))).collect()
}
fn choose(method: &str, title: &str, options: Options) -> Option<PathBuf> {
    let ask = || -> Result<Option<PathBuf>, Refusal> {
        let chooser = Portal::open("org.freedesktop.portal.FileChooser", |_| {})?;
        let answer = chooser.request(method, options, &|| true, |o| (portal::parent(), title, o))?;
        let uris = answer.get("uris").and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<String>::try_from(v).ok());
        Ok(uris.and_then(|u| from_uri(u.first()?)))
    };
    ask().unwrap_or_else(|e| {
        if e != Refusal::Refused {
            log::warn!("[System] the desktop's file window: {e}");
        }
        None
    })
}
/// A path as the portal takes one: bytes with a closing zero.
fn path_value(path: &str) -> Value<'static> {
    Value::from([path.as_bytes(), &[0]].concat())
}
pub(super) fn ask_for_folder(title: &str, current: &str) -> Option<String> {
    let mut options = Options::from([("directory", Value::from(true))]);
    if Path::new(current).is_dir() {
        options.insert("current_folder", path_value(current));
    }
    Some(choose("OpenFile", title, options)?.to_string_lossy().into_owned())
}
pub(super) fn ask_for_file(q: &FileQuestion) -> Option<String> {
    let mut options = Options::from([("filters", Value::from(vec![(q.kind.to_owned(), patterns(q.patterns))]))]);
    if let Some(name) = q.save_as {
        options.insert("current_name", Value::from(name.to_owned()));
    }
    let method = if q.save_as.is_some() { "SaveFile" } else { "OpenFile" };
    let mut path = choose(method, q.title.unwrap_or_default(), options)?;
    if q.save_as.is_some() && path.extension().is_none() {
        path.set_extension(q.extension);
    }
    Some(path.to_string_lossy().into_owned())
}

/// Wayland tells no program what is in front (docs/LINUX.md): animations play on.
pub fn full_screen_in_front() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lag-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn ffmpeg_gets_its_own_libraries() {
        let lag = folder("own-libraries");
        let ffmpeg = lag.join("ffmpeg/bin/ffmpeg");
        std::fs::create_dir_all(lag.join("lib")).unwrap();
        assert_eq!(own_libraries(&ffmpeg), None);
        std::fs::write(lag.join("lib/libavcodec.so.61"), "").unwrap();
        assert_eq!(own_libraries(&ffmpeg), Some(lag.join("lib")));
        std::fs::create_dir_all(lag.join("ffmpeg/lib")).unwrap();
        std::fs::write(lag.join("ffmpeg/lib/libavcodec.so.61"), "").unwrap();
        assert_eq!(own_libraries(&ffmpeg), Some(lag.join("ffmpeg/lib")));
        assert_eq!(own_libraries(Path::new("/usr/bin/ffmpeg")), None);
        assert_eq!(own_libraries(Path::new("ffmpeg")), None);
        std::fs::remove_dir_all(&lag).unwrap();
    }
    #[test]
    fn a_path_survives_the_way_to_a_uri_and_back() {
        let path = Path::new("/home/u/Відео/Lag/50% off #1.mp4");
        assert_eq!(to_uri(Path::new("/a b/c")), "file:///a%20b/c");
        assert_eq!(from_uri(&to_uri(path)).unwrap(), path);
        assert_eq!(from_uri("file://host/a").unwrap(), Path::new("/a"));
        assert_eq!(from_uri("smb://nas/a"), None);
    }
    #[test]
    fn patterns_ignore_the_case() {
        assert_eq!(patterns("*.mp4;*.ts"), [(0, "*.[mM][pP]4".to_owned()), (0, "*.[tT][sS]".to_owned())]);
    }
    #[test]
    fn trashed_files_can_be_put_back() {
        let dir = folder("trash");
        let bin = dir.join("Trash");
        for text in ["one", "two"] {
            let file = dir.join("тема.lag");
            std::fs::write(&file, text).unwrap();
            trash(&file, &bin, 1000).unwrap();
            assert!(!file.exists());
        }
        assert_eq!(std::fs::read_to_string(bin.join("files/тема.lag")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(bin.join("files/тема.lag.2")).unwrap(), "two");
        let note = std::fs::read_to_string(bin.join("info/тема.lag.2.trashinfo")).unwrap();
        assert!(note.starts_with("[Trash Info]\nPath=/") && note.contains("%D1%82"), "{note}");
        assert!(trash(&dir.join("gone"), &bin, 1000).is_err());
        assert_eq!(std::fs::read_dir(bin.join("info")).unwrap().count(), 2, "no note about a file that was not there");
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn a_second_lag_is_turned_away_until_the_first_ends() {
        let dir = folder("lock");
        let first = lock(&dir.join("lag.lock")).unwrap();
        assert!(lock(&dir.join("lag.lock")).is_none());
        drop(first);
        assert!(lock(&dir.join("lag.lock")).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
