//! Which programs play sound, and which process is which: `/proc` and the sound server's list of streams.
use super::AudioApp;
use crate::pulse::Client;
use std::{collections::HashMap, fs};

pub fn get_active_audio_apps() -> Vec<AudioApp> {
    let run = || -> crate::Result<Vec<AudioApp>> {
        let mut found = HashMap::new();
        for i in Client::connect()?.inputs()? {
            if i.paused || i.pid == Some(std::process::id()) {
                continue;
            }
            // a Windows game under Wine: its own name, not the loader's
            let real = i.pid.filter(|p| i.sandbox.is_none() && runs(*p, &i.program));
            let exe = real.and_then(program_name).unwrap_or(i.program);
            let display_name = if i.application.is_empty() { stem(&exe).to_owned() } else { i.application };
            if !exe.is_empty() {
                found.entry(exe.to_lowercase()).or_insert(AudioApp { exe_name: exe, display_name, icon_png: None });
            }
        }
        let mut apps: Vec<_> = found.into_values().collect();
        apps.sort_by_key(|a| a.display_name.to_lowercase());
        Ok(apps)
    };
    run().unwrap_or_else(|e| {
        log::debug!("[AudioSessionService] Session enumeration failed: {e}");
        Vec::new()
    })
}

/// One line of `/proc/<pid>/stat`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    pub parent: u32,
    /// Clock ticks after the start of the system: PID + this names one process for ever.
    pub started: u64,
    /// Up to 15 bytes of the program's name; changes when the process becomes another program.
    pub name: [u8; 15],
}
/// None = no such process (any more).
pub fn stat(pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}
/// `pid (name) state ppid …`: the name may hold spaces and brackets, so it is read from its last bracket on.
fn parse_stat(line: &str) -> Option<Stat> {
    let (before, rest) = line.rsplit_once(')')?;
    let rest: Vec<&str> = rest.split_ascii_whitespace().collect();
    let mut name = [0; 15];
    for (to, from) in name.iter_mut().zip(before.split_once('(')?.1.bytes()) {
        *to = from;
    }
    // a zombie runs no more, it only waits for its parent
    if matches!(rest.first(), None | Some(&("Z" | "X"))) {
        return None;
    }
    Some(Stat { parent: rest.get(1)?.parse().ok()?, started: rest.get(19)?.parse().ok()?, name })
}
/// When a running process was started. None = no such process (any more).
pub(crate) fn process_created(pid: u32) -> Option<u64> {
    stat(pid).map(|s| s.started)
}
/// Is `pid` the process `root` or one that it started (however deep)?
pub(crate) fn is_child(mut pid: u32, root: u32) -> bool {
    for _ in 0..64 {
        if pid == root {
            return true;
        }
        match stat(pid) {
            Some(s) if s.parent > 1 => pid = s.parent,
            _ => return false,
        }
    }
    false
}

/// Is the program that says it is process `pid` really that one? A sandboxed program knows only the PID it has
/// inside, which outside belongs to nobody or to somebody else.
pub(crate) fn runs(pid: u32, program: &str) -> bool {
    let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
    let exe = exe.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    let same = |name: Option<String>| name.is_some_and(|n| n.trim_end_matches(" (deleted)") == program);
    (program.is_empty() && process_created(pid).is_some())
        || same(exe.clone())
        || same(name_of(&command, exe.as_deref()))
        || same(name_of(&command, None))
}

/// The file name of the program a process runs. Under Wine and Proton that is the Windows program (`witcher3.exe`),
/// not the loader that runs it.
pub fn program_name(pid: u32) -> Option<String> {
    let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
    let exe = exe.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    name_of(&command, exe.as_deref())
}
fn name_of(command: &[u8], exe: Option<&str>) -> Option<String> {
    let first = command.split(|b| *b == 0).next().map(String::from_utf8_lossy).unwrap_or_default();
    let last = first.rsplit(['/', '\\']).next().unwrap_or_default();
    let loader = exe.is_none_or(|e| e.starts_with("wine"));
    if last.to_ascii_lowercase().ends_with(".exe") && (loader || first.contains('\\')) {
        return Some(last.to_owned());
    }
    // " (deleted)": the program was updated while it runs
    let name = exe.map(|e| e.trim_end_matches(" (deleted)")).unwrap_or(last);
    (!name.is_empty()).then(|| name.to_owned())
}
fn stem(exe: &str) -> &str {
    match exe.len().checked_sub(4) {
        Some(n) if exe.is_char_boundary(n) && exe[n..].eq_ignore_ascii_case(".exe") => &exe[..n],
        _ => exe,
    }
}

/// The process to capture for an app: of a tree of processes with the same name (Discord, browsers) the root,
/// because the sound comes from another branch of it; of several trees the oldest. The settings may name it as
/// Windows does ("Discord.exe").
pub fn find_process(exe: &str) -> Option<u32> {
    let wanted = stem(exe);
    let running: HashMap<u32, Stat> = fs::read_dir("/proc")
        .ok()?
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| program_name(*pid).is_some_and(|n| stem(&n).eq_ignore_ascii_case(wanted)))
        .filter_map(|pid| Some((pid, stat(pid)?)))
        .collect();
    root(&running)
}
fn root(running: &HashMap<u32, Stat>) -> Option<u32> {
    running
        .iter()
        .filter(|(_, s)| !running.contains_key(&s.parent))
        .min_by_key(|(pid, s)| (s.started, **pid))
        .map(|(pid, _)| *pid)
}

/// Windows has a meter for every program, which proves that a silent capture misses something. Here there is none;
/// a stream that ends or moves is opened again by the event that tells it (`pulse::pump_program`).
pub(crate) fn render_peaks() -> crate::Result<HashMap<u32, f32>> {
    Err(crate::AudioError("no meters".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_line_of_proc_with_a_nasty_name() {
        let line = "4242 (a) b (Z) R 17 4242 4242 0 -1 4194560 1 0 0 0 5 6 0 0 20 0 8 0 987654 1 2 3";
        let mut name = [0; 15];
        name[..7].copy_from_slice(b"a) b (Z");
        assert_eq!(parse_stat(line), Some(Stat { parent: 17, started: 987654, name }));
        assert_eq!(parse_stat("7 (gone) Z 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 55 0 0"), None);
        assert_eq!(parse_stat("rubbish"), None);
    }
    #[test]
    fn programs_are_named_by_what_they_are() {
        let game = b"Z:\\games\\The Witcher 3\\bin\\x64_dx12\\witcher3.exe\0-launch\0";
        assert_eq!(name_of(game, Some("wine64-preloader")).as_deref(), Some("witcher3.exe"));
        assert_eq!(name_of(b"/usr/lib/firefox/firefox\0", Some("firefox")).as_deref(), Some("firefox"));
        // a program that calls itself something else is still named by its file
        assert_eq!(name_of(b"nginx: worker\0", Some("nginx (deleted)")).as_deref(), Some("nginx"));
        assert_eq!(name_of(b"", None), None);
        assert_eq!(
            (stem("Discord.exe"), stem("Discord"), stem("é.EXE"), stem("exe")),
            ("Discord", "Discord", "é", "exe")
        );
    }
    #[test]
    fn of_a_tree_the_root_and_of_two_trees_the_older_one() {
        let s = |parent, started| Stat { parent, started, name: [0; 15] };
        let tree =
            HashMap::from([(50, s(2, 900)), (51, s(50, 901)), (52, s(51, 902)), (40, s(2, 950)), (41, s(40, 951))]);
        assert_eq!(root(&tree), Some(50));
        assert_eq!(root(&HashMap::new()), None);
    }
    #[test]
    fn this_very_process() {
        let me = std::process::id();
        assert!(process_created(me).is_some_and(|t| t > 0));
        assert!(process_created(u32::MAX - 1).is_none());
        assert!(is_child(me, me));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        assert!(is_child(child.id(), me));
        assert!(!is_child(me, child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(process_created(child.id()).is_none());
        let name = program_name(me).unwrap();
        assert!(name.starts_with("lag_audio"), "{name}");
        assert!(find_process(&name).is_some());
        assert!(runs(me, &name) && runs(me, "") && !runs(me, "Discord"));
    }
}
