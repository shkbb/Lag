#!/usr/bin/env bash
# Lag as a Flatpak in one file, from the archive that tools/release-linux.sh made. Needs flatpak-builder and git; the
# first run downloads the runtime from Flathub (for this user only) and builds libmpv.
#   bash lag-rs/tools/package-flatpak.sh <the folder with the archive>
set -euo pipefail
here="$(realpath "$(dirname "$0")")"
out="$(realpath "${1:?folder with the archive}")"
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' "$here/../Cargo.toml")"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/lag-flatpak"
hub=https://dl.flathub.org/repo/flathub.flatpakrepo
mkdir -p "$cache"
cp "$here/linux/flatpak.yml" "$cache/"
cp "$out/lag-$version-linux-x86_64.tar.zst" "$cache/lag.tar.zst"
cd "$cache"
flatpak remote-add --user --if-not-exists flathub "$hub"
# (no rofiles-fuse: it cannot be mounted everywhere, and it only guards the cache)
flatpak-builder --disable-rofiles-fuse --user --install-deps-from=flathub --force-clean --repo=repo --state-dir=state build flatpak.yml
flatpak build-bundle --runtime-repo="$hub" repo "$out/lag-$version-x86_64.flatpak" io.github.shkbb.Lag
ls -l "$out/lag-$version-x86_64.flatpak"
