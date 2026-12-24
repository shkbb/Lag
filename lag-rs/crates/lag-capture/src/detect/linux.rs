//! The programs that run, instead of their windows: on Wayland a program may not see the windows of others, so what
//! is in front or fills the screen is unknown here. The launchers tell more than on Windows, though: Steam, Heroic,
//! Lutris and Prism leave their marks in the environment of what they start, also under Wine and Proton. Which of
//! these processes is the game itself (and not an installer or a helper) shows the card: only the game keeps it busy.
use super::{catalog, gpu_history::GpuHistory, library::GameLibrary, Facts};
use lag_audio::sessions::{program_name, stat, Stat};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Program {
    pub path: String,
    pub exe: String,
    pub launched: bool,
    title: String,
}

#[derive(Default)]
pub(super) struct Scanner {
    /// What each process is, None = nothing that could be a game. Looked at once: a process keeps its number, start
    /// and name until it ends or becomes another program.
    seen: HashMap<u32, (Stat, Option<Program>)>,
    used: HashMap<u32, (Use, Instant)>,
    gpu: GpuHistory,
}
impl Scanner {
    /// Looks at every process anew (another launcher or library was found).
    pub(super) fn forget(&mut self) {
        self.seen.clear();
    }
    pub(super) fn scan(&mut self, _: Option<&str>, library: &GameLibrary) -> Vec<Facts> {
        let me = std::process::id();
        let running: Vec<(u32, Stat)> = pids().filter(|p| *p != me).filter_map(|p| Some((p, stat(p)?))).collect();
        let alive: HashSet<u32> = running.iter().map(|(pid, _)| *pid).collect();
        self.seen.retain(|pid, _| alive.contains(pid));
        self.used.retain(|pid, _| alive.contains(pid));
        for (pid, now) in running {
            // the parent changes when the launcher ends
            if self.seen.get(&pid).is_some_and(|(s, _)| (s.started, s.name) == (now.started, now.name)) {
                continue;
            }
            let candidate = |p: &Program| {
                let known = catalog::known_name(&p.exe).is_some();
                !catalog::is_excluded(&p.exe) && (known || p.launched || library.is_launcher_install(&p.path))
            };
            self.seen.insert(pid, (now, program(pid).filter(candidate)));
        }
        let games: Vec<(u32, &Program)> = self.seen.iter().filter_map(|(p, s)| Some((*p, s.1.as_ref()?))).collect();
        // a game made of several processes (browser engines) counts as the first of them: the others are its children
        let first = |mut pid: u32, program: &Program| {
            while let Some((Stat { parent: up, .. }, _)) = self.seen.get(&pid) {
                match self.seen.get(up) {
                    Some((_, Some(p))) if p.path == program.path && *up != pid => pid = *up,
                    _ => break,
                }
            }
            pid
        };
        let mut loads = HashMap::<u32, f64>::new();
        for (pid, program) in &games {
            let Some(now) = gpu_use(*pid) else { continue };
            let at = Instant::now();
            if let Some((before, then)) = self.used.insert(*pid, (now, at)) {
                *loads.entry(first(*pid, program)).or_default() +=
                    now.load_since(before, (at - then).as_nanos() as f64);
            }
        }
        self.gpu.push(&loads);
        let one = games.iter().filter(|(pid, program)| first(*pid, program) == *pid);
        one.map(|(pid, p)| Facts {
            hwnd: *pid as isize,
            pid: *pid,
            path: p.path.clone(),
            exe: p.exe.clone(),
            title: p.title.clone(),
            launched: p.launched,
            engine_window: false,
            fullscreen: false,
            focused: false,
            sustained_gpu: self.gpu.sustained(*pid),
        })
        .collect()
    }
}
fn pids() -> impl Iterator<Item = u32> {
    let all = fs::read_dir("/proc").into_iter().flatten().flatten();
    all.filter_map(|e| e.file_name().to_str()?.parse().ok())
}

pub(super) fn program(pid: u32) -> Option<Program> {
    let exe = program_name(pid)?;
    // the kernel's own threads and other users' processes have none
    let file = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = String::from_utf8_lossy(command.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
    // under Wine the file is the loader, the game is what it was told to run
    let wine = first.to_ascii_lowercase().ends_with(".exe") && first.ends_with(&exe);
    let path = if wine { first } else { file.to_string_lossy().trim_end_matches(" (deleted)").to_owned() };
    let environment = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    Some(describe(path, exe, &environment))
}
fn describe(path: String, exe: String, environment: &[u8]) -> Program {
    let variable = |name: &str| {
        let value = environment.split(|b| *b == 0).find_map(|v| v.strip_prefix(name.as_bytes())?.strip_prefix(b"="));
        value.map(|v| String::from_utf8_lossy(v).into_owned()).filter(|v| !v.is_empty() && v != "0")
    };
    let lower = path.to_lowercase();
    if matches!(exe.as_str(), "java" | "javaw") && variable("INST_MC_DIR").is_some() {
        return Program { path, exe, launched: true, title: "Minecraft".into() };
    }
    // the tools of the system and of Wine itself are started by the launchers too
    let system = ["/usr/", "/bin/", "/sbin/", "/lib", "/nix/store/", "/run/host/usr/", "c:\\windows\\"];
    let own = !system.iter().any(|s| lower.starts_with(s)) && !lower.contains("/ubuntu12_");
    let steam = variable("SteamAppId").or_else(|| variable("SteamGameId"));
    let marked = steam.is_some() || variable("HEROIC_APP_NAME").is_some() || variable("LUTRIS_GAME_UUID").is_some();
    let folder = variable("STEAM_COMPAT_INSTALL_PATH").map(PathBuf::from).or_else(|| steam_folder(&path));
    let title = steam.and_then(|id| steam_title(folder.as_deref()?, &id));
    let title = title.or_else(|| Some(folder?.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    // Proton and the runtime are Steam "games" themselves
    let tool = title.starts_with("Proton") || title.starts_with("SteamLinuxRuntime");
    Program { launched: marked && own && !tool, path, exe, title }
}
/// `…/steamapps/common/<game>` of a program in it, also of `Z:\…\steamapps\common\<game>\…`.
fn steam_folder(path: &str) -> Option<PathBuf> {
    let path = path.strip_prefix("Z:").or_else(|| path.strip_prefix("z:")).unwrap_or(path).replace('\\', "/");
    const COMMON: &str = "/steamapps/common/";
    let game = path.to_lowercase().find(COMMON)? + COMMON.len();
    let end = game + path.get(game..)?.find('/')?;
    Some(PathBuf::from(&path[..end]))
}
/// The game's name as the Steam library shows it.
fn steam_title(folder: &Path, id: &str) -> Option<String> {
    let manifest = folder.parent()?.parent()?.join(format!("appmanifest_{id}.acf"));
    let text = fs::read_to_string(manifest).ok()?;
    let name = text.lines().find_map(|l| l.trim().strip_prefix("\"name\""))?;
    Some(name.trim().trim_matches('"').to_owned()).filter(|n| !n.is_empty())
}

/// How much a process has used the card so far.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    /// Nanoseconds of drawing.
    Time(u64),
    /// Of so many cycles of the card, the ones used (Intel's xe).
    Cycles(u64, u64),
    /// The driver does not tell (NVIDIA's own): the process has the card open.
    Open,
}
impl Use {
    /// Percent of the time since `before`.
    fn load_since(self, before: Self, ns: f64) -> f64 {
        match (self, before) {
            (Self::Time(a), Self::Time(b)) if ns > 0. => a.saturating_sub(b) as f64 / ns * 100.,
            (Self::Cycles(a, all), Self::Cycles(b, then)) if all > then => {
                a.saturating_sub(b) as f64 / (all - then) as f64 * 100.
            }
            (Self::Open, Self::Open) => 100.,
            _ => 0.,
        }
    }
}
fn gpu_use(pid: u32) -> Option<Use> {
    let (mut clients, mut open) = (HashMap::new(), false);
    for fd in fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten() {
        let Ok(target) = fs::read_link(fd.path()) else { continue };
        let target = target.to_string_lossy();
        if target.starts_with("/dev/dri/") {
            let info = format!("/proc/{pid}/fdinfo/{}", fd.file_name().to_string_lossy());
            clients.extend(parse_client(&fs::read_to_string(info).unwrap_or_default()));
        } else if target.strip_prefix("/dev/nvidia").is_some_and(|n| n.parse::<u8>().is_ok()) {
            open = true;
        }
    }
    let total = clients.into_values().reduce(|a, b| match (a, b) {
        (Use::Time(a), Use::Time(b)) => Use::Time(a + b),
        (Use::Cycles(a, x), Use::Cycles(b, y)) => Use::Cycles(a + b, x.max(y)),
        (a, _) => a,
    });
    total.or(open.then_some(Use::Open))
}
/// One open handle of the card (the kernel's drm-usage-stats): whose it is, since a copy of a handle counts the same
/// work again, and the time its drawing took.
fn parse_client(info: &str) -> Option<((String, String), Use)> {
    let field = |name: &str| info.lines().find_map(|l| Some(l.strip_prefix(name)?.strip_prefix(':')?.trim()));
    let number = |name: &str| field(name)?.split_whitespace().next()?.parse::<u64>().ok();
    let client = (field("drm-pdev").unwrap_or_default().to_owned(), field("drm-client-id")?.to_owned());
    // amdgpu and nouveau; Intel
    let time = number("drm-engine-gfx").or_else(|| number("drm-engine-render")).map(Use::Time);
    let cycles = || Some(Use::Cycles(number("drm-cycles-rcs")?, number("drm-total-cycles-rcs")?));
    Some((client, time.or_else(cycles)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn env(v: &[&str]) -> Vec<u8> {
        v.join("\0").into_bytes()
    }
    #[test]
    fn launchers_mark_their_games() {
        let of =
            |path: &str, e: &[&str]| describe(path.into(), path.rsplit(['/', '\\']).next().unwrap().into(), &env(e));
        let steam = ["HOME=/home/me", "SteamAppId=292030"];
        let witcher = of(r"Z:\home\me\.steam\steamapps\common\The Witcher 3\bin\x64_dx12\witcher3.exe", &steam);
        assert!(witcher.launched);
        assert_eq!(witcher.title, "The Witcher 3", "no manifest here: the folder's name");
        assert!(of("/home/me/.steam/steamapps/common/dota 2 beta/game/bin/linuxsteamrt64/dota2", &steam).launched);
        // what runs around the game
        for around in [
            r"C:\windows\system32\services.exe",
            "/usr/bin/python3.12",
            "/home/me/.local/share/Steam/ubuntu12_32/reaper",
            "/home/me/.steam/steamapps/common/Proton 9.0/files/bin/wineserver",
        ] {
            assert!(!of(around, &steam).launched, "{around}");
        }
        assert!(!of("/home/me/bin/tool", &["SteamAppId=0"]).launched);
        assert!(!of("/home/me/bin/tool", &["XSteamAppId=5"]).launched);
        assert!(of(r"C:\Games\RocketLeague.exe", &["HEROIC_APP_NAME=Sugar"]).launched);
        assert!(of("/home/me/Games/celeste/Celeste", &["LUTRIS_GAME_UUID=1-2"]).launched);
        let java = of("/usr/lib/jvm/java-21/bin/java", &["INST_MC_DIR=/home/me/mc"]);
        assert!(java.launched && java.title == "Minecraft");
        assert!(!of("/usr/lib/jvm/java-21/bin/java", &[]).launched);
    }
    #[test]
    fn the_cards_time_is_counted_once_per_client() {
        let amd =
            "pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t42\ndrm-pdev:\t0000:0a:00.0\ndrm-engine-gfx:\t9000 ns\n";
        assert_eq!(parse_client(amd), Some((("0000:0a:00.0".into(), "42".into()), Use::Time(9000))));
        let xe = "drm-client-id:\t7\ndrm-cycles-rcs:\t500\ndrm-total-cycles-rcs:\t2000\n";
        assert_eq!(parse_client(xe).unwrap().1, Use::Cycles(500, 2000));
        assert_eq!(parse_client("drm-client-id:\t7\ndrm-engine-video:\t5 ns\n"), None, "a video player");
        assert_eq!(parse_client("pos:\t0\n"), None);
        assert_eq!(Use::Time(1_500).load_since(Use::Time(500), 2_000.), 50.);
        assert_eq!(Use::Cycles(900, 3000).load_since(Use::Cycles(500, 2000), 1.), 40.);
        assert_eq!(Use::Time(5).load_since(Use::Open, 9.), 0.);
    }
    #[test]
    fn a_running_game_is_found_with_its_name() {
        let library = std::env::temp_dir().join(format!("lag-games-{}", std::process::id()));
        let game = library.join("steamapps/common/Test Folder");
        fs::create_dir_all(&game).unwrap();
        fs::write(
            library.join("steamapps/appmanifest_77.acf"),
            "\"AppState\"\n{\n\t\"name\"\t\t\"Test: The Game\"\n}\n",
        )
        .unwrap();
        fs::copy("/bin/sleep", game.join("lagtestgame")).unwrap();
        let start = |name: &str| {
            let mut c = std::process::Command::new(name);
            c.arg("20").env("SteamAppId", "77").spawn().unwrap()
        };
        let mut processes = [start(game.join("lagtestgame").to_str().unwrap()), start("/bin/sleep")];
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut scanner = Scanner::default();
        let ours = |f: &Facts| f.exe == "lagtestgame" || f.pid == processes[1].id();
        let found: Vec<Facts> = scanner.scan(None, &GameLibrary::default()).into_iter().filter(ours).collect();
        assert_eq!(found.len(), 1, "the system's own sleep is no game");
        let f = &found[0];
        assert_eq!((f.pid, f.title.as_str(), f.launched), (processes[0].id(), "Test: The Game", true));
        assert!(!f.sustained_gpu);
        for p in &mut processes {
            p.kill().unwrap();
            p.wait().unwrap();
        }
        assert!(!scanner.scan(None, &GameLibrary::default()).iter().any(|f| f.exe == "lagtestgame"));
        fs::remove_dir_all(library).unwrap();
    }
}
