use crate::overlay::gpu_usage::GpuUsageProbe;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

/// Time of all cores since the start: idle, kernel (with idle), user.
pub(super) fn times() -> Option<(u64, u64, u64)> {
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe {
        GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).ok()?;
    }
    let value = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    Some((value(i), value(k), value(u)))
}
/// Bytes used, bytes in all.
pub(super) fn memory() -> Option<(u64, u64)> {
    let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut mem) }.ok()?;
    Some((mem.ullTotalPhys - mem.ullAvailPhys, mem.ullTotalPhys))
}
pub(super) struct Gpu(GpuUsageProbe);
impl Gpu {
    pub(super) fn new() -> Self {
        let mut probe = GpuUsageProbe::new();
        probe.sample();
        Self(probe)
    }
    pub(super) fn percent(&mut self) -> Option<f64> {
        self.0.collect().map(|s| s.total)
    }
}
