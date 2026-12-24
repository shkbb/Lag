//! Mirrors ViewModels/MainViewModel.cs:713-742 (Assets/save.wav and screenshot.wav).
#[cfg(windows)]
#[path = "sound/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "sound/linux.rs"]
mod os;

pub fn play(file: &'static str) {
    std::thread::spawn(move || {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // Standalone Cargo builds have no asset-copy stage. Keep the exact C# WAVs embedded as a
        // fallback; installed Assets/*.wav files still take precedence.
        let embedded: &[u8] = match file {
            "save.wav" => include_bytes!("assets/save.wav"),
            "screenshot.wav" => include_bytes!("assets/screenshot.wav"),
            _ => return,
        };
        if let Err(e) = os::play(&exe.with_file_name("Assets").join(file), embedded) {
            log::warn!("[MainViewModel] Failed to play sound '{file}': {e}");
        }
    });
}
