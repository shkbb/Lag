//! Keep the power-throttling opt-out. Leave GPU scheduling to Windows by default.
//! For recording starvation under full GPU load, LAG_GPU_PRIORITY=above-normal
//! requests class 3. The legacy mode reproduces the previous 5 -> 4 -> 3 policy.

use std::sync::Once;
use windows::core::{s, w};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
};

pub fn apply_once() {
    static ONCE: Once = Once::new();
    ONCE.call_once(apply);
}

fn apply() {
    unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0, // never throttle
        };
        if let Err(e) = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const _,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) {
            log::info!("[PerformanceGuard] power throttling opt-out failed: {}", e.message());
        }

        let classes: &[i32] = match std::env::var("LAG_GPU_PRIORITY").as_deref() {
            Ok("above-normal") => &[3],
            Ok("legacy") => &[5, 4, 3],
            _ => {
                log::info!("[PerformanceGuard] GPU scheduling priority unchanged (system default).");
                return;
            }
        };

        // gdi32!D3DKMTSetProcessSchedulingPriorityClass, resolved at runtime (not in the MinGW import libs).
        type SetPrio = unsafe extern "system" fn(HANDLE, i32) -> i32;
        let set: Option<SetPrio> = LoadLibraryW(w!("gdi32.dll"))
            .ok()
            .and_then(|m| GetProcAddress(m, s!("D3DKMTSetProcessSchedulingPriorityClass")))
            .map(|f| std::mem::transmute::<_, SetPrio>(f));
        let Some(set) = set else {
            log::info!("[PerformanceGuard] GPU priority failed: D3DKMTSetProcessSchedulingPriorityClass unavailable");
            return;
        };
        // 5 = Realtime (needs admin), 4 = High, 3 = AboveNormal.
        for &cls in classes {
            if set(GetCurrentProcess(), cls) == 0 {
                log::info!("[PerformanceGuard] GPU scheduling priority class set to {cls}.");
                return;
            }
        }
        log::info!("[PerformanceGuard] GPU scheduling priority unchanged (all classes denied \u{2014} not elevated?).");
    }
}
