//! `hotkeys.rs` on Windows: RegisterHotKey, and a low-level keyboard hook for push-to-talk and choosing a key.
use super::*;
use crossbeam_channel::{bounded, Sender};
use std::{cell::OnceCell, sync::atomic::AtomicU32};
use windows::Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS},
        WindowsAndMessaging::*,
    },
};

const REBIND: u32 = WM_APP + 11;
const FIRST_ID: i32 = 9000;
static OVERFLOW: AtomicBool = AtomicBool::new(false);
static TRACE: AtomicBool = AtomicBool::new(false);
thread_local! {
    static EVENTS: OnceCell<Sender<KeyEvent>> = const { OnceCell::new() };
}
#[derive(Clone, Copy)]
struct KeyEvent {
    vk: u32,
    down: bool,
}
unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && matches!(w.0 as u32, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
        let data = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if TRACE.load(Ordering::Relaxed) {
            log::info!(
                "[GlobalHotkeyManager] hook vk=0x{:02x} msg=0x{:x} injected={}",
                data.vkCode,
                w.0,
                data.flags.contains(LLKHF_INJECTED)
            );
        }
        let vk = match data.vkCode {
            0x10 => {
                if data.scanCode == 0x36 {
                    0xa1
                } else {
                    0xa0
                }
            }
            0x11 => {
                if data.flags.contains(LLKHF_EXTENDED) {
                    0xa3
                } else {
                    0xa2
                }
            }
            0x12 => {
                if data.flags.contains(LLKHF_EXTENDED) {
                    0xa5
                } else {
                    0xa4
                }
            }
            vk => vk,
        };
        EVENTS.with(|q| {
            if let Some(q) = q.get() {
                if q.try_send(KeyEvent { vk, down: matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) }).is_err() {
                    OVERFLOW.store(true, Ordering::Release);
                }
            }
        });
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}
unsafe extern "system" fn probe_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let data = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        log::info!("[HookProbe] vk=0x{:02x} msg=0x{:x}", data.vkCode, w.0);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}
/// Diagnostics (gpu-check `hookprobe`): a bare WH_KEYBOARD_LL on its own thread that only logs.
pub fn probe_hook(label: &'static str) {
    std::thread::spawn(move || unsafe {
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let module = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).ok();
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(probe_proc), module, 0) {
            Ok(_) => log::info!("[HookProbe] {label}: installed on thread {}", GetCurrentThreadId()),
            Err(e) => log::warn!("[HookProbe] {label}: failed {e}"),
        }
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    });
}
/// winit registers the process for KEYBOARD raw input when its event loop is created (only to emit
/// `DeviceEvent::Key`, which Slint never reads). Windows then stops calling this process's WH_KEYBOARD_LL hook
/// while one of its windows is in the foreground - so recording a new hotkey in Settings (Lag is the active
/// window right then) never saw the key press. Found by the settings audit 2026-11-17 with real injected keys
/// (and a bare PowerShell repro: RegisterRawInputDevices(keyboard) on its own window -> its LL hook gets 0 calls).
/// Dropping the keyboard registration restores the hook; window keyboard input (WM_KEYDOWN/WM_CHAR) is unaffected.
fn release_keyboard_raw_input() {
    use windows::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
    let dev =
        RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_REMOVE, hwndTarget: Default::default() };
    match unsafe { RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        Ok(()) => log::info!(
            "[GlobalHotkeyManager] keyboard raw input released (low-level hook sees keys while Lag is focused)."
        ),
        Err(e) => log::warn!("[GlobalHotkeyManager] could not release keyboard raw input: {e}"),
    }
}
pub(super) struct Keys {
    ids: [Arc<AtomicU32>; 2],
    stop: Sender<()>,
    shutdown: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}
impl Keys {
    pub(super) fn new(ui: Sink, config: Arc<Mutex<Config>>) -> Self {
        release_keyboard_raw_input();
        let ids = [Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0))];
        let registered = Arc::new(AtomicU32::new(u32::MAX));
        let shutdown = Arc::new(AtomicBool::new(false));
        let (events, rx) = bounded(1024);
        let (stop, stopped) = bounded(1);
        let mut threads = Vec::new();
        let (c, id, r, weak) = (config.clone(), ids[0].clone(), registered.clone(), ui.clone());
        let closing = shutdown.clone();
        threads.push(std::thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            id.store(GetCurrentThreadId(), Ordering::Release);
            let register = || {
                let config = c.lock().unwrap().clone();
                let mut flags = 0;
                for (i, (mods, vk)) in config.combos.into_iter().enumerate() {
                    let _ = UnregisterHotKey(None, FIRST_ID + i as i32);
                    if vk != 0 {
                        match RegisterHotKey(None, FIRST_ID + i as i32, HOT_KEY_MODIFIERS(mods | 0x4000), vk) {
                            Ok(()) => flags |= 1 << i,
                            Err(e) => log::warn!(
                                "[GlobalHotkeyService] Failed to register {} hotkey. Error: {}",
                                ACTIONS[i],
                                e.code().0 as u32 & 0xffff
                            ),
                        }
                    }
                }
                r.store(flags, Ordering::Release);
                if flags != 0 {
                    let list: Vec<String> =
                        ACTIONS.iter().zip(config.combos).map(|(a, (m, k))| format!("{a}(Mod={m}, Key={k})")).collect();
                    log::info!("[GlobalHotkeyService] Registered Win32 hotkeys: {}", list.join(", "));
                }
            };
            register();
            loop {
                if closing.load(Ordering::Acquire) {
                    break;
                }
                let result = GetMessageW(&mut msg, None, 0, 0).0;
                if result <= 0 {
                    if result == -1 {
                        log::warn!("[GlobalHotkeyService] GetMessage error.");
                    }
                    break;
                }
                if msg.message == REBIND {
                    register();
                }
                if msg.message == WM_HOTKEY {
                    if let Some(action) = msg.wParam.0.checked_sub(FIRST_ID as usize).filter(|a| *a < ACTIONS.len()) {
                        dispatch(&weak, action);
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            for i in 0..ACTIONS.len() as i32 {
                let _ = UnregisterHotKey(None, FIRST_ID + i);
            }
            log::info!("[GlobalHotkeyService] Message loop exited and hotkeys unregistered.");
        }));
        let id = ids[1].clone();
        let closing = shutdown.clone();
        threads.push(std::thread::spawn(move || unsafe {
            let _ = EVENTS.with(|q| q.set(events));
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            id.store(GetCurrentThreadId(), Ordering::Release);
            let module = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).ok();
            TRACE.store(std::env::var_os("LAG_HOTKEY_TRACE").is_some(), Ordering::Relaxed);
            match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0) {
                Ok(h) => {
                    if TRACE.load(Ordering::Relaxed) {
                        log::info!("[GlobalHotkeyManager] keyboard hook installed on thread {}.", GetCurrentThreadId());
                    }
                    let mut last = 1;
                    while !closing.load(Ordering::Acquire) {
                        last = GetMessageW(&mut msg, None, 0, 0).0;
                        if last <= 0 {
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let _ = UnhookWindowsHookEx(h);
                    log::info!(
                        "[GlobalHotkeyManager] keyboard hook removed (GetMessage={last}, closing={}).",
                        closing.load(Ordering::Acquire)
                    );
                }
                Err(e) => log::warn!("[GlobalHotkeyManager] hook failed: {e}"),
            }
        }));
        let (c, weak) = (config, ui);
        threads.push(std::thread::spawn(move || {
            let mut mods = 0u32;
            let mut held = [false;256];
            // LAG_HOTKEY_TRACE=1: log every key the hook delivers (hotkey debugging; never on by default)
            let trace = std::env::var_os("LAG_HOTKEY_TRACE").is_some();
            loop {
                if OVERFLOW.swap(false,Ordering::AcqRel) {
                    mods=0;held.fill(false);
                    while rx.try_recv().is_ok() {}
                    push_to_talk(&weak, false);
                }
                let event = crossbeam_channel::select! {recv(stopped) -> _ => break, recv(rx) -> e => match e {Ok(e)=>e,Err(_)=>break},default(Duration::from_millis(50))=>continue};
                let bit = modifier_bit(event.vk);
                if trace { log::info!("[GlobalHotkeyManager] key vk=0x{:02x} down={} capturing={}", event.vk, event.down, CAPTURING.load(Ordering::Acquire)); }
                if event.down {mods |= bit;} else {mods &= !bit;}
                let repeated = held.get(event.vk as usize).copied().unwrap_or(false);
                if let Some(h) = held.get_mut(event.vk as usize) {*h = event.down;}
                let cfg = c.lock().unwrap().clone();
                if event.down && !repeated && capture_key(event.vk, mods) {
                    continue;
                }
                if cfg.ptt_enabled && event.vk == cfg.ptt && (!are_suppressed() || !event.down) {
                    if !repeated || !event.down {
                        log::info!("[GlobalHotkeyService] push-to-talk {}.", if event.down { "held" } else { "released" });
                    }
                    push_to_talk(&weak, event.down);
                }
                // Keep SharpHook's required-modifier subset semantics for additional held modifiers.
                // Exact combos have a single authority: RegisterHotKey. Fallback also handles conflicts.
                if event.down && !repeated && cfg.combos[0].1 != 0 && event.vk == cfg.combos[0].1
                    && mods & cfg.required == cfg.required && !are_suppressed()
                    && (mask_to_win32(mods) != cfg.combos[0].0 || registered.load(Ordering::Acquire)&1 == 0) {
                    dispatch(&weak,0);
                }
            }
        }));
        Self { ids, stop, shutdown, threads }
    }
    pub(super) fn rebind(&self) {
        let id = self.ids[0].load(Ordering::Acquire);
        if id != 0 {
            unsafe {
                let _ = PostThreadMessageW(id, REBIND, WPARAM(0), LPARAM(0));
            }
        }
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.stop.try_send(());
        for id in &self.ids {
            let id = id.load(Ordering::Acquire);
            if id != 0 {
                unsafe {
                    let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Real OS input (F21 via SendInput, a key no app reacts to): run by hand with `-- --ignored`.
    #[test]
    #[ignore]
    fn low_level_hook_sees_injected_keys() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let (tx, rx) = bounded(64);
        let tid = Arc::new(AtomicU32::new(0));
        let t2 = tid.clone();
        let th = std::thread::spawn(move || unsafe {
            let _ = EVENTS.with(|q| q.set(tx));
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let module = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).ok();
            let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0).expect("hook");
            t2.store(GetCurrentThreadId(), Ordering::Release);
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(h);
        });
        while tid.load(Ordering::Acquire) == 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(300));
        let ev = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0x84),
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe { SendInput(&[ev(false), ev(true)], std::mem::size_of::<INPUT>() as i32) };
        let got: Vec<_> =
            (0..2).filter_map(|_| rx.recv_timeout(Duration::from_secs(2)).ok()).map(|e| (e.vk, e.down)).collect();
        unsafe {
            let _ = PostThreadMessageW(tid.load(Ordering::Acquire), WM_QUIT, WPARAM(0), LPARAM(0));
        }
        let _ = th.join();
        assert_eq!(got, [(0x84, true), (0x84, false)]);
    }
}
