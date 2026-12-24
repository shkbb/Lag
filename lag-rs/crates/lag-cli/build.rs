use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        // the package keeps Lag's own FFmpeg in lib next to the program (as in lag-app/build.rs)
        println!("cargo:rustc-link-arg-bins=-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib");
        return;
    }
    // lag-cli.exe has Lag's icon; without windres the build still succeeds
    let ico = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../InstantReplay/Assets/icon.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let (rc, obj) = (out.join("icon.rc"), out.join("icon.o"));
    let plain = ico.to_string_lossy().replace('\\', "/");
    if std::fs::write(&rc, format!("1 ICON \"{plain}\"\n")).is_err() {
        return;
    }
    for tool in ["windres", "x86_64-w64-mingw32-windres"] {
        let made = Command::new(tool).arg(&rc).args(["-O", "coff", "-o"]).arg(&obj).status();
        if made.is_ok_and(|s| s.success()) {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
            return;
        }
    }
    println!("cargo:warning=windres not found: lag-cli.exe is built without its icon");
}
