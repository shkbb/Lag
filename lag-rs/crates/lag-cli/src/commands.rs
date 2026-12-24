//! `lag-cli <command>`
use crate::{
    app,
    clips::{self, Clip},
    config::{self, Hardware, Item},
    session::{filled, Session, Tone},
    term, theme, Message,
};
use lag_cloud::ProviderKind;
use lag_core::i18n::tr;
use lag_service::{cloud::CloudService, library, remote, stats, system};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
    time::Duration,
};

type Done = Result<(), String>;
/// The command as it is typed and the i18n key of what it does.
const COMMANDS: [(&str, &str); 17] = [
    ("", "Cli_Cmd_Open"),
    ("daemon", "Cli_Cmd_Daemon"),
    ("save", "Settings_Hotkey_SaveReplay"),
    ("record", "Settings_Hotkey_Record"),
    ("pause", "Settings_Hotkey_Pause"),
    ("screenshot", "Settings_Hotkey_Screenshot"),
    ("list [--json]", "Cli_Cmd_List"),
    ("trim FILE START-END", "Cli_Cmd_Trim"),
    ("merge FILE FILE... [-o FILE]", "Cli_Cmd_Merge"),
    ("config [NAME [VALUE]]", "Cli_Cmd_Config"),
    ("devices", "Cli_Cmd_Devices"),
    ("theme [NAME]", "Cli_Cmd_Theme"),
    ("theme new NAME", "Cli_Cmd_ThemeNew"),
    ("stats [--json]", "Stats_Keep"),
    ("cloud", "Cli_Cmd_Cloud"),
    ("help", "Cli_Help"),
    ("version", "Cli_Cmd_Version"),
];

/// One line of output. A reader that has gone (`| head`) is no error.
fn out(line: impl AsRef<str>) {
    let _ = writeln!(std::io::stdout(), "{}", line.as_ref());
}
pub fn run(args: &[String], messages: &Receiver<Message>) -> Done {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] => alone(|| app::run(messages)),
        ["daemon"] => alone(|| daemon(messages)),
        // the hotkeys' own names, for the Lag that runs
        [command @ ("save" | "record" | "pause" | "screenshot")] => {
            let known = remote::known(command).filter(|c| remote::send(c));
            known.map(|_| ()).ok_or_else(|| tr("Cli_NotRunning").to_owned())
        }
        ["list"] => list(false),
        ["list", "--json"] => list(true),
        ["trim", file, range] => made(clips::trim(&existing(file)?, read_range(range)?)),
        ["trim", file, start, end] => made(clips::trim(&existing(file)?, read_range(&format!("{start}-{end}"))?)),
        ["merge", ref files @ ..] => merge(files),
        ["config"] => settings(),
        ["config", name] => setting(find(name)?),
        ["config", name, ref value @ ..] => set(find(name)?, &value.join(" ")),
        ["devices"] => devices(),
        ["theme"] => themes(),
        ["theme", "new", name] => new_theme(name),
        ["theme", name] => {
            theme::load(name)?;
            theme::choose(name).map_err(|e| e.to_string())
        }
        ["stats"] => statistics(false),
        ["stats", "--json"] => statistics(true),
        ["cloud"] => alone(|| clouds(&online())),
        ["cloud", "connect", ref which @ ..] => alone(|| connect(which, messages)),
        ["cloud", "disconnect", number] => alone(|| disconnect(number)),
        ["help" | "--help" | "-h"] => {
            help();
            Ok(())
        }
        ["version" | "--version" | "-V"] => {
            out(format!("lag-cli {}", env!("CARGO_PKG_VERSION")));
            Ok(())
        }
        _ => Err(format!("{}\n{}: lag-cli help", filled("Cli_Unknown", &[&args.join(" ")]), tr("Cli_Help"))),
    }
}
/// For what only one Lag at a time may do.
fn alone(work: impl FnOnce() -> Done) -> Done {
    let _instance = system::acquire_single_instance().ok_or_else(|| tr("Cli_Running").to_owned())?;
    let options = lag_core::filelog::Options::for_user();
    let _log = options
        .and_then(|o| lag_core::filelog::FileLog::install(lag_core::filelog::Options { console: false, ..o }).ok());
    system::raise_timer_resolution();
    work()
}
fn help() {
    out(format!("Lag {} — {}\n", env!("CARGO_PKG_VERSION"), tr("Cli_About")));
    for (command, about) in COMMANDS {
        out(format!("  {:<38} {}", format!("lag-cli {command}"), tr(about)));
    }
    if let Some(folder) = theme::folder() {
        out(format!("\n{}: {}", tr("Theme_OpenFolder"), folder.display()));
    }
}
fn existing(file: &str) -> Result<PathBuf, String> {
    let path = std::path::absolute(file).unwrap_or_else(|_| file.into());
    if path.is_file() {
        return Ok(path);
    }
    // a name from `lag-cli list`
    let clip = library::resolve_library_dir(&config::load()).join(file);
    clip.is_file().then_some(clip).ok_or_else(|| filled("Cli_NoFile", &[file]))
}
fn read_range(text: &str) -> Result<(f64, Option<f64>), String> {
    clips::read_range(text).ok_or_else(|| format!("{}. {}", filled("Cli_BadValue", &[text]), tr("Cli_TrimRange")))
}
fn made(file: Result<PathBuf, String>) -> Done {
    file.map(|f| out(f.display().to_string()))
}
fn merge(args: &[&str]) -> Done {
    let (files, to) = match args.iter().position(|a| *a == "-o") {
        Some(at) => (&args[..at], Some(args.get(at + 1).ok_or("-o FILE")?)),
        None => (args, None),
    };
    let to = to.map(|t| std::path::absolute(t).unwrap_or_else(|_| t.into()));
    if let Some(there) = to.as_ref().filter(|t| t.exists()) {
        return Err(filled("Cli_FileExists", &[&there.display().to_string()]));
    }
    let files = files.iter().map(|f| existing(f)).collect::<Result<Vec<_>, _>>()?;
    if files.len() < 2 {
        return Err(tr("Editor_MergeHint").into());
    }
    made(clips::merge(&files, to, &|_| {}))
}

/// Records at once and tells what happens, until it is asked to end.
fn daemon(messages: &Receiver<Message>) -> Done {
    term::hear_quit();
    let mut session = Session::new(config::load());
    if stats::news() {
        out(format!("{}. lag-cli config telemetry", tr("Telemetry_Notice")));
        stats::told();
    }
    session.toggle();
    let mut target = None;
    let mut failed = None;
    while !term::asked_to_quit() {
        for notice in session.turn() {
            let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), notice.text);
            out(line);
            // the screen was refused, or the recording cannot start: nothing will come of it
            if notice.tone == Tone::Bad && !session.active() && session.phase == crate::session::Phase::Idle {
                failed = failed.or(Some(notice.text));
            }
        }
        if session.active() && session.target != target {
            target.clone_from(&session.target);
            if let Some(name) = &target {
                out(format!("{}  {}: {name}", chrono::Local::now().format("%H:%M:%S"), tr("Toast_NowRecording")));
            }
        }
        if failed.is_some() {
            break;
        }
        if let Ok(first) = messages.recv_timeout(Duration::from_millis(500)) {
            for message in std::iter::once(first).chain(messages.try_iter()) {
                if let Message::Work(work) = message {
                    work();
                }
            }
        }
    }
    session.end();
    failed.map_or(Ok(()), Err)
}

fn json(clip: &Clip) -> serde_json::Value {
    serde_json::json!({
        "file": clip.path,
        "game": clip.game,
        "favorite": clip.favorite,
        "screenshot": clip.image,
        "seconds": clip.seconds,
        "bytes": clip.bytes,
        "recorded": clip.recorded.to_rfc3339(),
    })
}
fn list(as_json: bool) -> Done {
    let clips = clips::scan(&library::resolve_library_dir(&config::load()));
    if as_json {
        let all: Vec<_> = clips.iter().map(json).collect();
        out(serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?);
        return Ok(());
    }
    if clips.is_empty() {
        out(tr("Library_EmptyTitle"));
    }
    for c in clips {
        let star = if c.favorite { '★' } else { ' ' };
        out(format!("{star} {:>16}  {:>7}  {:>9}  {}  {}", c.date(), c.length(), c.size(), c.file(), c.title()));
    }
    Ok(())
}
fn find(name: &str) -> Result<&'static Item, String> {
    config::find(name).ok_or_else(|| format!("{}\nlag-cli config", filled("Cli_UnknownSetting", &[name])))
}
/// Only what the setting needs: asking the encoders takes a second.
fn hardware_for(item: &Item, s: &lag_core::settings::SettingsData) -> Hardware {
    match item.id {
        "display" | "gpu" | "codec" | "microphone" | "output" => Hardware::probe(s),
        _ => Hardware::default(),
    }
}
fn settings() -> Done {
    let s = config::load();
    let h = Hardware::probe(&s);
    for (group, items) in config::GROUPS {
        out(format!("\n{}", tr(group).to_uppercase()));
        for item in *items {
            let (word, _) = config::value(item, &s, &h);
            out(format!("  {:<18} {:<28} {}", item.id, if word.is_empty() { "—" } else { &word }, tr(item.label)));
        }
    }
    Ok(())
}
fn setting(item: &Item) -> Done {
    let s = config::load();
    let h = hardware_for(item, &s);
    let (word, shown) = config::value(item, &s, &h);
    out(if word == shown || word.is_empty() { shown } else { format!("{word}  ({shown})") });
    out(format!("\n{}", tr(item.label)));
    if !item.about.is_empty() {
        out(tr(item.about));
    }
    let words: Vec<_> = config::choices(item, &h).into_iter().map(|c| c.word).collect();
    if !words.is_empty() {
        out(filled("Cli_Allowed", &[&words.join(", ")]));
    }
    Ok(())
}
fn set(item: &Item, text: &str) -> Done {
    let mut s = config::load();
    let h = hardware_for(item, &s);
    config::set(item, &mut s, text, &h)
        .map_err(|allowed| format!("{}. {}", filled("Cli_BadValue", &[text]), filled("Cli_Allowed", &[&allowed])))?;
    config::save(&s).map_err(|e| e.to_string())?;
    // the Lag that runs, if any
    remote::send(remote::SETTINGS);
    let (word, shown) = config::value(item, &s, &h);
    out(format!("{}: {}", tr(item.label), if shown == "—" && !word.is_empty() { word } else { shown }));
    Ok(())
}
fn devices() -> Done {
    let s = config::load();
    let h = Hardware::probe(&s);
    for id in ["display", "gpu", "codec", "microphone", "output"] {
        let item = find(id)?;
        let now = config::value(item, &s, &h).0;
        out(format!("{} ({id})", tr(item.label)));
        for c in config::choices(item, &h) {
            let mark = if c.word == now { '▸' } else { ' ' };
            out(if c.word == c.shown {
                format!("  {mark} {}", c.word)
            } else {
                format!("  {mark} {}  {}", c.word, c.shown)
            });
        }
        out("");
    }
    Ok(())
}
fn themes() -> Done {
    let now = theme::chosen();
    for (id, name) in theme::list() {
        out(format!("{} {id:<20} {name}", if id == now { '▸' } else { ' ' }));
    }
    Ok(())
}
fn new_theme(name: &str) -> Done {
    let base = theme::load(&theme::chosen()).or_else(|_| theme::load(theme::DEFAULT))?;
    let file = theme::create(name, &base).map_err(|e| filled("Cli_NoTheme", &[&e]))?;
    theme::choose(name).map_err(|e| e.to_string())?;
    out(filled("Cli_ThemeCreated", &[&file.display().to_string()]));
    Ok(())
}
fn statistics(as_json: bool) -> Done {
    let now = stats::current();
    if as_json {
        let all = serde_json::json!({
            "since": now.since, "replays": now.replays, "replay_seconds": now.replay_seconds,
            "replay_bytes": now.replay_bytes, "longest_replay": now.longest_replay, "screenshots": now.screenshots,
            "recorded_seconds": now.recorded_seconds, "games": now.games, "best_day": now.best_day,
        });
        out(serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?);
        return Ok(());
    }
    let lines = stats::lines(&now);
    if lines.is_empty() {
        out(tr("Cli_NoStatistics"));
    }
    for (label, text) in lines {
        out(format!("{:<34} {text}", tr(label)));
    }
    Ok(())
}

fn online() -> std::rc::Rc<CloudService> {
    let cloud = CloudService::load();
    cloud.go_online();
    cloud
}
fn provider(kind: ProviderKind) -> &'static str {
    tr(match kind {
        ProviderKind::GoogleDrive => "Cloud_GoogleDrive",
        ProviderKind::Dropbox => "Cloud_Dropbox",
        ProviderKind::OneDrive => "Cloud_OneDrive",
        ProviderKind::Folder => "Cloud_Folder",
        ProviderKind::WebDav => "Cloud_WebDav",
    })
}
fn clouds(cloud: &CloudService) -> Done {
    let view = cloud.view();
    for (i, a) in view.accounts.iter().enumerate() {
        out(format!("{}  {}  {}", i + 1, provider(a.settings.provider), a.settings.display_name));
    }
    if view.accounts.is_empty() {
        out(tr("Cli_NoCloud"));
    }
    out("\nlag-cli cloud connect google | dropbox | onedrive | folder PATH\nlag-cli cloud disconnect NUMBER");
    Ok(())
}
fn connect(which: &[&str], messages: &Receiver<Message>) -> Done {
    let cloud = online();
    let before = cloud.view().accounts.len();
    match which {
        ["google"] => cloud.connect_oauth(ProviderKind::GoogleDrive),
        ["dropbox"] => cloud.connect_oauth(ProviderKind::Dropbox),
        ["onedrive"] => cloud.connect_oauth(ProviderKind::OneDrive),
        ["folder", path] if Path::new(path).is_absolute() => cloud.connect_folder(path),
        _ => return clouds(&cloud),
    }
    if cloud.view().connecting {
        out(tr("Cloud_Connecting"));
    }
    term::hear_quit();
    while cloud.view().connecting && !term::asked_to_quit() {
        if let Ok(Message::Work(work)) = messages.recv_timeout(Duration::from_millis(300)) {
            work();
        }
    }
    let view = cloud.view();
    if let Some(error) = view.error {
        return Err(tr(error).into());
    }
    if view.accounts.len() > before {
        out(tr("Cli_CloudConnected"));
    }
    clouds(&cloud)
}
fn disconnect(number: &str) -> Done {
    let cloud = online();
    let at = number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    let id = at.and_then(|i| cloud.view().accounts.get(i).map(|a| a.settings.id.clone()));
    cloud.disconnect(&id.ok_or_else(|| filled("Cli_BadValue", &[number]))?);
    // the sign-in is taken back at the provider on a thread
    std::thread::sleep(Duration::from_secs(2));
    clouds(&cloud)
}
