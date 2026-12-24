#!/usr/bin/env bash
# Lag in a real window that nobody sees: a virtual KDE compositor with its own session bus, no sound server.
#   tools/linux-window.sh <Lag> <script for --gpu-check> <output folder> [folder with clips]
# `X11=1` runs Lag through Xwayland. Needs kwin and spectacle. Settings, state and cache are temporary.
set -eu
lag=$(realpath "$1") script=$(realpath "$2") clips=${4:+$(realpath "$4")}
mkdir -p "$3"; out=$(realpath "$3")
home=$(mktemp -d); trap 'rm -rf "$home"' EXIT
mkdir -m 700 "$home/run"; mkdir -p "$home/config/Lag" "$home/state" "$home/cache" "$home/videos"
export XDG_RUNTIME_DIR=$home/run XDG_CONFIG_HOME=$home/config XDG_STATE_HOME=$home/state XDG_CACHE_HOME=$home/cache
export PULSE_SERVER=none PIPEWIRE_REMOTE=none LAG_AO=null KWIN_SCREENSHOT_NO_PERMISSION_CHECKS=1 QT_QPA_PLATFORM=wayland
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
printf '{"LibraryPath":"%s"}\n' "${clips:-$home/videos}" > "$home/config/Lag/settings.json"
cat > "$home/session" <<END
#!/usr/bin/env bash
${X11:+unset WAYLAND_DISPLAY}
[ -n "${X11:-}" ] || unset DISPLAY
echo "WAYLAND_DISPLAY=\${WAYLAND_DISPLAY:-} DISPLAY=\${DISPLAY:-}" > "$out/session.txt"
export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" # kwin drops it
run=(timeout ${LIMIT:-90} "$lag" --gpu-check "$script" "$out")
# Slint takes X11 when it sees WSL: hidden from this one process, in mounts of its own
[ -n "${X11:-}" ] || [ ! -e /run/WSL ] || run=(unshare -rm bash -c 'mount -t tmpfs none /run && mount -t tmpfs none /proc/sys/fs/binfmt_misc && exec unshare -U --map-user='$(id -u)' --map-group='$(id -g)' "\$@"' - "\${run[@]}")
"\${run[@]}" > "$out/log.txt" 2>&1
echo "Lag: exit \$?" >> "$out/log.txt"
END
chmod +x "$home/session"
${SOFT_GL:+env LIBGL_ALWAYS_SOFTWARE=1} timeout $((${LIMIT:-90} + 15)) dbus-run-session -- kwin_wayland --virtual --width "${WIDTH:-1600}" --height "${HEIGHT:-1000}" \
    ${X11:+--xwayland} --no-lockscreen --exit-with-session "$home/session" > "$out/kwin.txt" 2>&1 || true
cat "$out/log.txt"
