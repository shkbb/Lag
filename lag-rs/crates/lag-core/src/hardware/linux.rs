//! What Linux tells about the machine: XDG folders, /sys (GPUs, monitors), /proc (CPU, memory, mounts) and
//! PipeWire (`pw-dump`). Read-only. Every parser takes its text or its root folder, so the tests run on fixtures.
use super::{GpuProfile, MicrophoneInfo, MonitorInfo, GIB};
use std::{
    ffi::{CStr, CString},
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

/// The decimal sign of the user's locale (LC_NUMERIC), without touching the process-wide locale.
pub(super) fn decimal_separator() -> String {
    // SAFETY: a private locale object, freed once; the text it returns is copied before that.
    unsafe {
        let locale = libc::newlocale(libc::LC_NUMERIC_MASK, c"".as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return ".".into();
        }
        let text = libc::nl_langinfo_l(libc::RADIXCHAR, locale);
        let text = if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().into_owned() };
        libc::freelocale(locale);
        if text.is_empty() {
            ".".into()
        } else {
            text
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}
/// An XDG base folder: the variable when it is an absolute path (the spec ignores others), else `~/<default>`.
fn base_dir(variable: Option<std::ffi::OsString>, home: Option<PathBuf>, default: &str) -> Option<PathBuf> {
    variable.map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home.map(|h| h.join(default)))
}
/// Settings and themes: what `%APPDATA%` is on Windows.
pub fn config_dir() -> Option<PathBuf> {
    base_dir(std::env::var_os("XDG_CONFIG_HOME"), home(), ".config")
}
/// Data Lag keeps for itself (metadata, thumbnails, cloud index): what `%LOCALAPPDATA%` is on Windows.
pub fn local_appdata() -> Option<PathBuf> {
    base_dir(std::env::var_os("XDG_DATA_HOME"), home(), ".local/share")
}
pub fn documents() -> Option<PathBuf> {
    user_folder("XDG_DOCUMENTS_DIR", "Documents")
}
pub fn videos() -> Option<PathBuf> {
    user_folder("XDG_VIDEOS_DIR", "Videos")
}
pub fn pictures() -> Option<PathBuf> {
    user_folder("XDG_PICTURES_DIR", "Pictures")
}
/// The folder the desktop environment uses, whatever its language ("Відео"), from `user-dirs.dirs`.
fn user_folder(key: &str, default: &str) -> Option<PathBuf> {
    let home = home()?;
    let file = config_dir().and_then(|c| fs::read_to_string(c.join("user-dirs.dirs")).ok()).unwrap_or_default();
    let folder = parse_user_dirs(&file, key, &home).unwrap_or_else(|| home.join(default));
    if sandboxed() && in_memory(&folder.join("Lag")) {
        return Some(local_appdata()?.join(default));
    }
    Some(folder)
}
/// Lag runs as a Flatpak: it has folders of its own instead of the user's, and asks the portals for the rest.
pub fn sandboxed() -> bool {
    Path::new("/.flatpak-info").exists()
}
/// A folder of the user that the sandbox was not given (or that does not exist) can be written to all the same, and
/// is gone when Lag closes: it is in memory only.
fn in_memory(folder: &Path) -> bool {
    const TMPFS: i64 = 0x0102_1994;
    let Some(there) = folder.ancestors().find(|p| p.exists()) else { return true };
    let Ok(path) = std::ffi::CString::new(there.as_os_str().as_encoded_bytes()) else { return true };
    // SAFETY: a zeroed statfs is valid, and the call fills it for a path that ends with a zero.
    let (failed, it) = unsafe {
        let mut it: libc::statfs = std::mem::zeroed();
        (libc::statfs(path.as_ptr(), &mut it) != 0, it)
    };
    failed || it.f_type as i64 == TMPFS
}
fn parse_user_dirs(file: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let value = file.lines().find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix('='))?;
    let value = value.trim().trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\");
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // `$HOME/` alone means "this folder is not used"
    (path.is_absolute() && path != home.join("")).then_some(path)
}

fn text(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}
fn hex(path: impl AsRef<Path>) -> Option<u32> {
    u32::from_str_radix(text(path)?.trim_start_matches("0x"), 16).ok()
}
/// `card0`, `card1`, ... or their connectors `card1-DP-1`, in a stable order.
fn drm_entries(root: &Path, connectors: bool) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(u32, String, PathBuf)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (card, connector) = match name.strip_prefix("card")?.split_once('-') {
                Some((card, connector)) => (card.to_owned(), Some(connector.to_owned())),
                None => (name["card".len()..].to_owned(), None),
            };
            (connector.is_some() == connectors).then_some(())?;
            Some((card.parse().ok()?, connector.unwrap_or_default(), e.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, name, path)| (name, path)).collect()
}

pub(super) fn probe_gpus() -> Vec<GpuProfile> {
    let names = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"]
        .iter()
        .find_map(|p| fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    gpus_in(Path::new("/sys/class/drm"), &names, nvidia_memory)
}
/// `memory` answers for the cards whose driver does not publish their memory in /sys (NVIDIA).
fn gpus_in(root: &Path, names: &str, memory: impl Fn(&str) -> Option<i64>) -> Vec<GpuProfile> {
    let mut found = Vec::new();
    for (_, card) in drm_entries(root, false) {
        let device = card.join("device");
        // virtual cards (vkms, a VM's simple framebuffer) have no PCI identity
        let (Some(vendor_id), Some(id)) = (hex(device.join("vendor")), hex(device.join("device"))) else { continue };
        let amd = |file: &str| text(device.join(file)).and_then(|s| s.parse::<i64>().ok());
        let slot = fs::canonicalize(&device).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
        let vram = amd("mem_info_vram_total")
            .or_else(|| memory(&slot.unwrap_or_default()).filter(|_| vendor_id == 0x10de))
            .or_else(|| largest_bar(&text(device.join("resource"))?))
            .unwrap_or(0);
        found.push(GpuProfile {
            index: found.len() as i32,
            name: pci_name(names, vendor_id, id),
            vendor_id,
            dedicated_vram_bytes: vram,
            shared_memory_bytes: amd("mem_info_gtt_total").unwrap_or(0),
        });
    }
    found
}
/// The biggest memory window of a PCI device: with resizable BAR all of its memory, without it 256 MB (the card
/// then counts as integrated, which only matters next to a second card).
fn largest_bar(resource: &str) -> Option<i64> {
    let size = |line: &str| {
        let mut v = line.split_whitespace().map(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16));
        let (start, end) = (v.next()?.ok()?, v.next()?.ok()?);
        (end > start).then_some((end - start + 1) as i64)
    };
    // the first six lines are the BARs; the seventh is the ROM
    resource.lines().take(6).filter_map(size).max()
}
fn nvidia_memory(slot: &str) -> Option<i64> {
    let out = Command::new("nvidia-smi")
        .args(["--query-gpu=pci.bus_id,memory.total", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    parse_nvidia_memory(&String::from_utf8_lossy(&out.stdout), slot)
}
/// `00000000:01:00.0, 12282` (MiB); /sys names the same slot `0000:01:00.0`.
fn parse_nvidia_memory(csv: &str, slot: &str) -> Option<i64> {
    let tail = |s: &str| s.split_once(':').map(|(_, t)| t.to_ascii_lowercase());
    csv.lines().find_map(|line| {
        let (bus, mib) = line.split_once(',')?;
        (tail(bus.trim())? == tail(slot)?).then(|| mib.trim().parse::<i64>().ok().map(|m| m * 1024 * 1024))?
    })
}
/// The marketing name from the system's PCI list: `Navi 21 [Radeon RX 6800]` -> `AMD Radeon RX 6800`.
fn pci_name(names: &str, vendor: u32, device: u32) -> String {
    let short = match vendor {
        0x10de => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        _ => "GPU",
    };
    let (vendor_key, device_key) = (format!("{vendor:04x}  "), format!("\t{device:04x}  "));
    let mut lines = names.lines().skip_while(|l| !l.starts_with(&vendor_key)).skip(1);
    let name = lines
        .by_ref()
        .take_while(|l| l.starts_with('\t') || l.starts_with('#'))
        .find_map(|l| l.strip_prefix(&device_key));
    match name {
        Some(name) => {
            let name = name.rsplit_once('[').and_then(|(_, n)| n.strip_suffix(']')).unwrap_or(name);
            if name.starts_with(short) {
                name.to_owned()
            } else {
                format!("{short} {name}")
            }
        }
        None => format!("{short} {vendor:04X}:{device:04X}"),
    }
}

pub(super) fn monitors() -> Vec<MonitorInfo> {
    monitors_in(Path::new("/sys/class/drm"))
}
/// The connected monitors under the names every compositor uses (`DP-1`). The kernel knows neither the mode in
/// use nor the refresh rate without DRM rights: the size is the monitor's preferred one, the rate stays 0
/// (unknown). Wayland has no primary monitor either: the first one stands for it.
fn monitors_in(root: &Path) -> Vec<MonitorInfo> {
    let mut found: Vec<MonitorInfo> = Vec::new();
    for (name, path) in drm_entries(root, true) {
        if text(path.join("status")).as_deref() != Some("connected") {
            continue;
        }
        let modes = text(path.join("modes")).unwrap_or_default();
        let Some((width, height)) = modes.lines().next().and_then(parse_mode) else { continue };
        let edid = fs::read(path.join("edid")).unwrap_or_default();
        found.push(MonitorInfo {
            index: found.len() as i32,
            is_primary: found.is_empty(),
            device_name: name,
            width,
            height,
            refresh_rate: 0,
            stable_id: edid_id(&edid).unwrap_or_default(),
            ..Default::default()
        });
    }
    found
}
/// `3440x1440`, `1920x1080i`
fn parse_mode(mode: &str) -> Option<(u32, u32)> {
    let (w, h) = mode.trim().split_once('x')?;
    Some((w.parse().ok()?, h.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?))
}
/// Maker, model and serial number from the monitor itself (`GSM-5BD3-0001A2B3`): the same on any port.
fn edid_id(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 || edid[..8] != [0, 255, 255, 255, 255, 255, 255, 0] {
        return None;
    }
    let maker = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| (b'A' - 1 + ((maker >> shift) & 31) as u8) as char;
    let model = u16::from_le_bytes([edid[10], edid[11]]);
    let serial = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
    Some(format!("{}{}{}-{model:04X}-{serial:08X}", letter(10), letter(5), letter(0)))
}

/// (microphones, outputs) of the running PipeWire. The id is the node name: it survives a restart.
fn audio_devices() -> Result<(Vec<MicrophoneInfo>, Vec<MicrophoneInfo>), String> {
    let out = Command::new("pw-dump").output().map_err(|e| format!("pw-dump: {e}"))?;
    if !out.status.success() {
        return Err(format!("pw-dump: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    parse_pw_dump(&out.stdout)
}
fn parse_pw_dump(json: &[u8]) -> Result<(Vec<MicrophoneInfo>, Vec<MicrophoneInfo>), String> {
    let nodes: Vec<serde_json::Value> = serde_json::from_slice(json).map_err(|e| format!("pw-dump: {e}"))?;
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    for node in &nodes {
        let props = &node["info"]["props"];
        let get = |key: &str| props[key].as_str().filter(|s| !s.is_empty());
        let (Some(class), Some(id)) = (get("media.class"), get("node.name")) else { continue };
        let name = get("node.description").or_else(|| get("node.nick")).unwrap_or(id);
        let device = || MicrophoneInfo { id: id.into(), name: name.into() };
        if class == "Audio/Source" || class == "Audio/Source/Virtual" || class == "Audio/Duplex" {
            inputs.push(device());
        }
        if class == "Audio/Sink" || class == "Audio/Duplex" {
            outputs.push(device());
        }
    }
    Ok((inputs, outputs))
}
pub(super) fn microphones() -> Result<Vec<MicrophoneInfo>, String> {
    audio_devices().map(|d| d.0)
}
pub(super) fn outputs() -> Result<Vec<MicrophoneInfo>, String> {
    audio_devices().map(|d| d.1)
}

pub(super) fn cpu_name() -> Option<String> {
    parse_colon_field(&fs::read_to_string("/proc/cpuinfo").ok()?, "model name")
}
pub(super) fn memory_bytes() -> Option<u64> {
    let field = parse_colon_field(&fs::read_to_string("/proc/meminfo").ok()?, "MemTotal")?;
    field.split_whitespace().next()?.parse::<u64>().ok().map(|kib| kib * 1024)
}
fn parse_colon_field(file: &str, key: &str) -> Option<String> {
    let value = |l: &str| l.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_owned());
    file.lines().find_map(value).filter(|v| !v.is_empty())
}

/// (mount point, free GiB, total GiB) of the file system that holds `path` or will hold it once made.
pub(super) fn disk(path: &Path) -> Option<(String, f64, f64)> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let existing = fs::canonicalize(existing).ok()?;
    let c = CString::new(existing.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: NUL-terminated path and a structure of the right type to fill.
    if unsafe { libc::statvfs(c.as_ptr(), s.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs succeeded.
    let s = unsafe { s.assume_init() };
    let gib = |blocks: u64| blocks as f64 * s.f_frsize as f64 / GIB;
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let point = mount_point(&mounts, &existing).unwrap_or_else(|| "/".into());
    // f_bavail: what this user may write (ext4 keeps a reserve for root)
    Some((point, gib(s.f_bavail), gib(s.f_blocks)))
}
fn mount_point(mountinfo: &str, path: &Path) -> Option<String> {
    mountinfo
        .lines()
        .filter_map(|l| Some(unescape(l.split(' ').nth(4)?)))
        .filter(|m| path.starts_with(m))
        .max_by_key(String::len)
}
/// The kernel writes a space, a tab, a line break and a backslash of a mount point as `\040`, `\011`, ...
fn unescape(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let code = (b == b'\\').then(|| tail.get(..3)).flatten();
        match code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 8).ok()) {
            Some(byte) => {
                out.push(byte);
                rest = &tail[3..];
            }
            None => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `Arch Linux (Linux 6.18.58)` for the log header.
pub(crate) fn os_name() -> String {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"'));
    let kernel = text("/proc/sys/kernel/osrelease").unwrap_or_else(|| "?".into());
    format!("{} (Linux {kernel})", name.unwrap_or("Linux"))
}
pub(crate) fn machine_name() -> Option<String> {
    text("/proc/sys/kernel/hostname").filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    const NAMES: &str = "# list\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t67df  Ellesmere [Radeon RX 470/480/570/570X/580/580X/590]\n\t\t1043 0517  a board\n\t164e  Raphael\n10de  NVIDIA Corporation\n\t2786  AD104 [GeForce RTX 4070]\n";

    fn write(path: PathBuf, data: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    #[test]
    fn a_folder_in_memory_is_told_from_one_on_the_disk() {
        assert!(in_memory(Path::new("/dev/shm/lag/not/there")));
        assert!(!in_memory(Path::new("/proc/self")));
    }
    #[test]
    fn user_dirs_follow_the_desktop_language() {
        let home = Path::new("/home/u");
        let file =
            "# comment\nXDG_VIDEOS_DIR=\"$HOME/Відео\"\nXDG_DOCUMENTS_DIR=\"/data/docs\"\nXDG_MUSIC_DIR=\"$HOME/\"\n";
        assert_eq!(parse_user_dirs(file, "XDG_VIDEOS_DIR", home).unwrap(), Path::new("/home/u/Відео"));
        assert_eq!(parse_user_dirs(file, "XDG_DOCUMENTS_DIR", home).unwrap(), Path::new("/data/docs"));
        assert_eq!(parse_user_dirs(file, "XDG_MUSIC_DIR", home), None);
        assert_eq!(parse_user_dirs(file, "XDG_PICTURES_DIR", home), None);
    }
    #[test]
    fn xdg_base_folders_ignore_relative_paths() {
        let home = || Some(PathBuf::from("/home/u"));
        assert_eq!(base_dir(Some("/cfg".into()), home(), ".config").unwrap(), Path::new("/cfg"));
        assert_eq!(base_dir(Some("cfg".into()), home(), ".config").unwrap(), Path::new("/home/u/.config"));
        assert_eq!(base_dir(None, home(), ".config").unwrap(), Path::new("/home/u/.config"));
        assert_eq!(base_dir(None, None, ".config"), None);
    }
    #[test]
    fn two_cards_are_read_from_sys() {
        let root = crate::test_directory("drm-gpus");
        // an AMD card, an NVIDIA card (its memory comes from its own tool) and a virtual one
        for (file, data) in [
            ("card1/device/vendor", "0x1002\n"),
            ("card1/device/device", "0x67df\n"),
            ("card1/device/mem_info_vram_total", "8589934592\n"),
            ("card1/device/mem_info_gtt_total", "16702095360\n"),
            ("card0/device/vendor", "0x10de\n"),
            ("card0/device/device", "0x2786\n"),
            ("card0/device/resource", "0x00000000f0000000 0x00000000ffffffff 0x0000000000140204\n0x0 0x0 0x0\n"),
            ("card2/uevent", ""),
            ("card1-DP-1/status", "connected\n"),
            ("renderD128/dev", "226:128\n"),
        ] {
            write(root.join(file), data);
        }
        let gpus = gpus_in(&root, NAMES, |_| Some(12282 << 20));
        assert_eq!(gpus.len(), 2);
        assert_eq!((gpus[0].name.as_str(), gpus[0].dedicated_vram_bytes), ("NVIDIA GeForce RTX 4070", 12282 << 20));
        assert_eq!(gpus[1].name, "AMD Radeon RX 470/480/570/570X/580/580X/590");
        assert_eq!((gpus[1].vendor().as_str(), gpus[1].vram_gib(), gpus[1].is_integrated()), ("AMD", 8.0, false));
        // no nvidia-smi: the PCI window is all that is known
        assert_eq!(gpus_in(&root, NAMES, |_| None)[0].dedicated_vram_bytes, 256 << 20);
        assert_eq!(pci_name(NAMES, 0x1002, 0x164e), "AMD Raphael");
        assert_eq!(pci_name(NAMES, 0x1002, 0x9999), "AMD 1002:9999");
        assert_eq!(pci_name("", 0x8086, 0x56a0), "Intel 8086:56A0");
    }
    #[test]
    fn nvidia_memory_is_matched_by_slot() {
        let csv = "00000000:01:00.0, 12282\n00000000:0A:00.0, 8192\n";
        assert_eq!(parse_nvidia_memory(csv, "0000:0a:00.0"), Some(8192 << 20));
        assert_eq!(parse_nvidia_memory(csv, "0000:02:00.0"), None);
        assert_eq!(parse_nvidia_memory("NVIDIA-SMI has failed\n", "0000:01:00.0"), None);
    }
    #[test]
    fn connected_monitors_keep_their_names_and_identity() {
        let root = crate::test_directory("drm-monitors");
        let mut edid = vec![0, 255, 255, 255, 255, 255, 255, 0, 0x1e, 0x6d, 0xd3, 0x5b, 0xb3, 0xa2, 0x01, 0x00];
        edid.resize(256, 0);
        write(root.join("card1-DP-1/status"), "connected\n");
        write(root.join("card1-DP-1/modes"), "3440x1440\n2560x1440\n");
        write(root.join("card1-DP-1/edid"), &edid);
        write(root.join("card1-HDMI-A-1/status"), "disconnected\n");
        write(root.join("card1-HDMI-A-1/modes"), "");
        write(root.join("card2-HDMI-A-2/status"), "connected\n");
        write(root.join("card2-HDMI-A-2/modes"), "1920x1080i\n");
        let m = monitors_in(&root);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].device_name.as_str(), m[0].width, m[0].height, m[0].is_primary), ("DP-1", 3440, 1440, true));
        assert_eq!(m[0].stable_id, "GSM-5BD3-0001A2B3");
        assert_eq!((m[1].device_name.as_str(), m[1].height, m[1].index), ("HDMI-A-2", 1080, 1));
        assert!(!m[1].is_primary && m[1].stable_id.is_empty());
    }
    #[test]
    fn pipewire_devices_are_split_into_inputs_and_outputs() {
        let json = r#"[
          {"id":0,"type":"PipeWire:Interface:Core","info":{"props":{"core.name":"pipewire-0"}}},
          {"id":51,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Source","node.name":"alsa_input.usb-Mic","node.description":"USB Mic"}}},
          {"id":52,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Sink","node.name":"alsa_output.pci","node.nick":"ALC"}}},
          {"id":60,"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Stream/Output/Audio","node.name":"Discord"}}},
          {"id":61,"type":"PipeWire:Interface:Link","info":null}]"#;
        let (inputs, outputs) = parse_pw_dump(json.as_bytes()).unwrap();
        assert_eq!(inputs, [MicrophoneInfo { id: "alsa_input.usb-Mic".into(), name: "USB Mic".into() }]);
        assert_eq!(outputs, [MicrophoneInfo { id: "alsa_output.pci".into(), name: "ALC".into() }]);
        assert!(parse_pw_dump(b"").is_err());
    }
    #[test]
    fn mount_points_and_proc_fields() {
        let info = "22 1 8:2 / / rw - ext4 /dev/sda2 rw\n40 22 8:3 / /mnt/My\\040Disk rw - ext4 /dev/sdb1 rw\n41 22 8:4 / /mnt/My rw - ext4 /dev/sdc1 rw\n";
        assert_eq!(mount_point(info, Path::new("/mnt/My Disk/Lag")).unwrap(), "/mnt/My Disk");
        assert_eq!(mount_point(info, Path::new("/mnt/Mya/Lag")).unwrap(), "/");
        assert_eq!(unescape("a\\\\b\\134"), "a\\\\b\\");
        assert_eq!(
            parse_colon_field("processor\t: 0\nmodel name\t: AMD Ryzen 7 9700X\n", "model name").unwrap(),
            "AMD Ryzen 7 9700X"
        );
    }
}
