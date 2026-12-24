#!/usr/bin/env bash
# What of Lag already builds and passes its tests on Linux (docs/LINUX.md). Grows with the port: a crate or a
# module that works there is added here and must not break again.
#   bash lag-rs/tools/linux-check.sh          (needs Rust, a C linker, libmpv's development package, ffmpeg)
# From Windows, in WSL: the build goes to the Linux disk, not into lag-rs/target.
set -euo pipefail
cd "$(dirname "$0")/.."
# rust-toolchain / the user's override may name the Windows toolchain
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-stable}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/lag-linux-target}"
# the FFmpeg that Lag brings along, and where the tests find it
export LAG_FFMPEG_DIR="${LAG_FFMPEG_DIR:-$(bash tools/ffmpeg-linux.sh)}"
export LD_LIBRARY_PATH="$LAG_FFMPEG_DIR/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
# never a sound from a test, whatever it does
export PULSE_SERVER=none PIPEWIRE_REMOTE=none
# the app finds no desktop, and its settings and caches are thrown away
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
mkdir -m 700 "$home/run"
export XDG_RUNTIME_DIR="$home/run" XDG_CONFIG_HOME="$home/config" XDG_STATE_HOME="$home/state"
export XDG_CACHE_HOME="$home/cache"
nice -n 19 cargo test --locked -p lag-core -p lag-cloud -p lag-cloud-drive -p lag-theme-file -p lag-audio -p lag-capture -p lag-ffi -p lag-player --lib --tests "$@"
nice -n 19 cargo test --locked -p lag-service --lib --tests "$@"
nice -n 19 cargo test --locked -p lag-cli "$@"
nice -n 19 cargo test --locked -p lag-app --bin Lag "$@"
