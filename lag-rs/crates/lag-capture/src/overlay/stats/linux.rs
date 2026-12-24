use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Time of all cores since the start: idle, kernel (with idle), user.
pub(super) fn times() -> Option<(u64, u64, u64)> {
    parse_times(&fs::read_to_string("/proc/stat").ok()?)
}
/// `cpu  user nice system idle iowait irq softirq steal …`; the guests' time is part of the user's.
fn parse_times(stat: &str) -> Option<(u64, u64, u64)> {
    let mut v = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace().map(|n| n.parse::<u64>());
    let mut next = || v.next()?.ok();
    let (user, nice, system) = (next()?, next()?, next()?);
    let idle = next()? + next().unwrap_or(0);
    let rest = next().unwrap_or(0) + next().unwrap_or(0) + next().unwrap_or(0);
    Some((idle, system + rest + idle, user + nice))
}
/// Bytes used, bytes in all.
pub(super) fn memory() -> Option<(u64, u64)> {
    parse_memory(&fs::read_to_string("/proc/meminfo").ok()?)
}
fn parse_memory(info: &str) -> Option<(u64, u64)> {
    let kib = |name: &str| {
        let rest = info.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?;
        rest.split_whitespace().next()?.parse::<u64>().ok()
    };
    let total = kib("MemTotal")?;
    Some((total.saturating_sub(kib("MemAvailable")?) * 1024, total * 1024))
}
/// How long a card slept (its driver counts the milliseconds) when it was last asked.
struct Sleep {
    counter: PathBuf,
    last: Option<(u64, Instant)>,
}
impl Sleep {
    fn percent(&mut self) -> Option<f64> {
        let asleep = fs::read_to_string(&self.counter).ok()?.trim().parse().ok()?;
        let now = Instant::now();
        let (before, then) = self.last.replace((asleep, now))?;
        awake(asleep.checked_sub(before)?, now - then)
    }
}
/// The part of the time a card was not asleep, in percent.
fn awake(asleep_ms: u64, passed: Duration) -> Option<f64> {
    let passed = passed.as_secs_f64() * 1000.0;
    // the driver's clock and ours do not tick together: too short a time says nothing
    (passed >= 100.0).then(|| (100.0 * (1.0 - asleep_ms as f64 / passed)).clamp(0.0, 100.0))
}
/// The busiest card, as its driver tells it: amdgpu says how busy it is, Intel's drivers (i915, xe) how long the card
/// slept. NVIDIA's says it only through its own library.
pub(super) struct Gpu {
    busy: Vec<PathBuf>,
    sleep: Vec<Sleep>,
}
impl Gpu {
    pub(super) fn new() -> Self {
        Self::at(Path::new("/sys/class/drm"))
    }
    fn at(drm: &Path) -> Self {
        let cards: Vec<PathBuf> = fs::read_dir(drm).into_iter().flatten().flatten().map(|c| c.path()).collect();
        let files = |name: &str| cards.iter().map(|c| c.join(name)).filter(|p| p.exists()).collect::<Vec<_>>();
        let intel = ["gt/gt0/rc6_residency_ms", "device/tile0/gt0/gtidle/idle_residency_ms"];
        let sleep = intel.into_iter().flat_map(files).map(|counter| Sleep { counter, last: None }).collect();
        Self { busy: files("device/gpu_busy_percent"), sleep }
    }
    pub(super) fn percent(&mut self) -> Option<f64> {
        let read = |p: &PathBuf| fs::read_to_string(p).ok()?.trim().parse::<f64>().ok();
        let busy = self.busy.iter().filter_map(read);
        busy.chain(self.sleep.iter_mut().filter_map(Sleep::percent)).max_by(f64::total_cmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_kernels_tables_are_read() {
        assert_eq!(parse_times("cpu  100 5 30 800 20 1 2 3 0 0\ncpu0 1 2 3 4\n"), Some((820, 856, 105)));
        assert_eq!(parse_times("cpu0 1 2 3 4\n"), None);
        let info = "MemTotal:       1000 kB\nMemFree: 10 kB\nMemAvailable:    400 kB\n";
        assert_eq!(parse_memory(info), Some((600 * 1024, 1000 * 1024)));
    }
    #[test]
    fn a_card_that_sleeps_half_the_time_is_half_busy() {
        assert_eq!(awake(500, Duration::from_secs(1)), Some(50.0));
        assert_eq!(awake(1003, Duration::from_secs(1)), Some(0.0));
        assert_eq!(awake(0, Duration::from_millis(5)), None);
        let drm = std::env::temp_dir().join(format!("lag-drm-{}", std::process::id()));
        let card = drm.join("card1/gt/gt0");
        fs::create_dir_all(&card).unwrap();
        fs::write(card.join("rc6_residency_ms"), "1000\n").unwrap();
        let mut gpu = Gpu::at(&drm);
        assert_eq!(gpu.percent(), None, "nothing to compare with yet");
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(gpu.percent(), Some(100.0));
        fs::remove_dir_all(&drm).unwrap();
    }
}
