#!/usr/bin/env bash
# FFmpeg for the Linux build of Lag: the same 7.1.5 commit as the Windows one, prebuilt by BtbN. Unpacks it once
# into the cache, checks its SHA-256 and prints the folder (bin/ include/ lib/).
#   LAG_FFMPEG_DIR="$(bash lag-rs/tools/ffmpeg-linux.sh)"
set -euo pipefail
tag=autobuild-2026-06-30-13-34
name=ffmpeg-n7.1.5-1-g7d0e842004-linux64-gpl-shared-7.1
sum=d1726e0a7b3a31f6cc1f77dbc43c7198e83a1d27d362aa333e6b71df62bbbcf2
dir="${XDG_CACHE_HOME:-$HOME/.cache}/lag-ffmpeg/$name"
if [ ! -e "$dir/lib/libavcodec.so.61" ]; then
    root="$(cd "$(dirname "$0")/.." && pwd)"
    mkdir -p "$(dirname "$dir")"
    tmp="$(mktemp -d "$(dirname "$dir")/unpack.XXXXXX")"
    trap 'rm -rf "$tmp"' EXIT
    archive="$root/vendor/dl/ffmpeg-linux/$name.tar.xz"
    if [ ! -f "$archive" ]; then
        archive="$tmp/ffmpeg.tar.xz"
        curl -fsSL --retry 2 -o "$archive" "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$name.tar.xz"
    fi
    echo "$sum  $archive" | sha256sum -c --status || { echo "FFmpeg: wrong checksum of $archive" >&2; exit 1; }
    mkdir "$tmp/out"
    tar -xJf "$archive" -C "$tmp/out" --strip-components=1
    rm -rf "$dir"
    mv "$tmp/out" "$dir"
fi
echo "$dir"
