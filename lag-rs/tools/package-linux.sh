#!/usr/bin/env bash
# The Linux packages of Lag from an existing release build, all with the same files: an archive, .deb (Debian, Ubuntu),
# and, where the tools for them are, Arch's package with a folder for the AUR (makepkg) and .rpm (rpmbuild; Fedora,
# openSUSE). Nothing is downloaded or installed here.
#   bash lag-rs/tools/package-linux.sh <output folder>
# There are two programs, each with packages of its own: `lag` (the window) and `lag-cli` (the terminal). Both bring
# their own FFmpeg; libmpv and the rest come from the distribution. A library that is opened at run time shows up in no
# `ldd`: a new one goes into all the lists below.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$(realpath -m "${1:?output folder}")"
target="${CARGO_TARGET_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/lag-linux-target}"
ffmpeg="${LAG_FFMPEG_DIR:-$(bash tools/ffmpeg-linux.sh)}"
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([0-9.]*\)".*/\1/p' Cargo.toml)"
[ -n "$version" ] && [ -x "$target/release/Lag" ] && [ -x "$target/release/lag-cli" ]
work="$(mktemp -d)"
# makepkg writes the path of its folder into the package: one without the user's name
arch="$(mktemp -d -p /tmp lag-arch.XXXXXX)"
trap 'rm -rf "$work" "$arch"' EXIT
site="https://github.com/shkbb/Lag"
mkdir -p "$out"

files() { # <package> <program>: what both have, in $work/<package>
    local lag="$work/$1/usr/lib/$1" name library
    mkdir -p "$lag"/{lib,ffmpeg/bin,rnnoise} "$work/$1/usr/"{bin,share/"licenses/$1"}
    # line tables stay in the build folder for crash reports
    strip -o "$lag/$2" "$target/release/$2"
    for name in avcodec avdevice avfilter avformat avutil postproc swresample swscale; do
        for library in "$ffmpeg/lib/lib$name.so."*; do
            # only the name the programs ask for (libavcodec.so.61), as a file
            [[ $library =~ \.so\.[0-9]+$ ]] && install -m755 "$(realpath "$library")" "$lag/lib/$(basename "$library")"
        done
    done
    install -m755 "$ffmpeg/bin/ffmpeg" "$ffmpeg/bin/ffprobe" "$lag/ffmpeg/bin/"
    install -m644 ../InstantReplay/rnnoise/* "$lag/rnnoise/"
    ln -s "../lib/$1/$2" "$work/$1/usr/bin/$1"
    install -m644 ../LICENSE "$work/$1/usr/share/licenses/$1/LICENSE"
    install -m644 ../installer/TERMS.txt "$work/$1/usr/share/licenses/$1/TERMS"
    install -m644 "$ffmpeg/LICENSE.txt" "$work/$1/usr/share/licenses/$1/LICENSE-FFmpeg"
    # everything the program is linked with is either in the package or named in depends=
    local missing
    missing="$(env -u LD_LIBRARY_PATH ldd "$lag/$2" | grep 'not found' || true)"
    [ -z "$missing" ] || { echo "missing: $missing" >&2; exit 1; }
}

files lag Lag
ui="$work/lag/usr/lib/lag/ui"
cp -r crates/lag-app/ui "$ui"
find "$ui" -type d -exec chmod 755 {} + -o -type f -exec chmod 644 {} +
install -Dm644 tools/linux/io.github.shkbb.Lag.metainfo.xml -t "$work/lag/usr/share/metainfo"
"$work/lag/usr/lib/lag/Lag" --desktop-files "$work/lag/usr/share" /usr/lib/lag/Lag
LD_LIBRARY_PATH="$work/lag/usr/lib/lag/lib" "$work/lag/usr/lib/lag/ffmpeg/bin/ffmpeg" -hide_banner -version | head -1

files lag-cli lag-cli
id=io.github.shkbb.LagCli
install -Dm644 /dev/stdin "$work/lag-cli/usr/share/applications/$id.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=Lag CLI
Comment=Instant replay in the terminal
Exec=lag-cli
Icon=$id
Terminal=true
Categories=AudioVideo;Recorder;ConsoleOnly;
ENTRY
(cd "$work/lag/usr/share/icons" && find . -name io.github.shkbb.Lag.png) | while read -r icon; do
    install -Dm644 "$work/lag/usr/share/icons/$icon" "$work/lag-cli/usr/share/icons/$(dirname "$icon")/$id.png"
done
"$work/lag-cli/usr/lib/lag-cli/lag-cli" version

packages() { # <package> <program> <about>, with $details and the lists window_* of what only the window needs
local name="$1" about="$3" files="$work/$1" lag="$work/$1/usr/lib/$1" glibc archive deb
# the oldest glibc that has everything this build asks for
glibc="$(objdump -T "$lag/$2" "$lag"/lib/* "$lag"/ffmpeg/bin/* | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)"
glibc="${glibc#GLIBC_}"

archive="$name-$version-linux-x86_64.tar.zst"
tar --owner=0 --group=0 --sort=name -C "$files" -c usr | zstd -q -12 -T0 -f -o "$out/$archive"

# .deb: an `ar` of three files, no tool of Debian is needed. The newer systems renamed two libraries (t64).
deb="$work/$name-deb"
mkdir -p "$deb/control"
cat > "$deb/control/control" <<DEB
Package: $name
Version: $version
Architecture: amd64
Maintainer: shkbb <shkbb@users.noreply.github.com>
Section: video
Priority: optional
Homepage: $site
Installed-Size: $(du -sk "$files" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libegl1, libgles2, libgbm1, libdrm2, libva2, libva-drm2,
 libpipewire-0.3-0t64 | libpipewire-0.3-0, libcurl4t64 | libcurl4, libsecret-1-0, libpulse0, pipewire-bin,
 xdg-desktop-portal, xdg-utils$window_deb
Recommends: va-driver-all | va-driver
Description: $about
$details
DEB
(cd "$files" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$deb/control/md5sums"
echo 2.0 > "$deb/debian-binary"
tar --owner=0 --group=0 --sort=name -C "$deb/control" -cJf "$deb/control.tar.xz" ./control ./md5sums
tar --owner=0 --group=0 --sort=name -C "$files" -cJf "$deb/data.tar.xz" ./usr
rm -f "$out/${name}_${version}_amd64.deb"
(cd "$deb" && ar rcD "$out/${name}_${version}_amd64.deb" debian-binary control.tar.xz data.tar.xz)

if command -v makepkg >/dev/null; then
    recipe() { # <name> <source lines>
        cat <<PKG
# Maintainer: shkbb <shkbb@users.noreply.github.com>
pkgname=$1
pkgver=$version
pkgrel=1
pkgdesc="$about"
arch=(x86_64)
url="$site"
license=(GPL-3.0-only)
depends=(glibc gcc-libs libglvnd mesa curl libpipewire pipewire libpulse libsecret libva libdrm xdg-desktop-portal
    xdg-utils$window_arch)
optdepends=('libva-intel-driver: recording on older Intel cards'
            'intel-media-driver: recording on Intel cards'$window_opt)
options=(!strip !debug)
$2
PKG
    }
    mkdir -p "$arch/$name" "$out/aur/$name-bin"
    recipe "$name" "package() { cp -a '$files/usr' \"\$pkgdir/\"; }" > "$arch/$name/PKGBUILD"
    (cd "$arch/$name" && PKGDEST="$out" makepkg --force --nodeps --noconfirm >/dev/null)
    # what goes to the AUR: it takes the archive of the release on GitHub
    recipe "$name-bin" "provides=($name)
conflicts=($name)
source=(\"\$url/releases/download/\$pkgver/$name-\$pkgver-linux-x86_64.tar.zst\")
sha256sums=('$(sha256sum "$out/$archive" | cut -d' ' -f1)')
package() { cp -a \"\$srcdir/usr\" \"\$pkgdir/\"; }" > "$out/aur/$name-bin/PKGBUILD"
    (cd "$out/aur/$name-bin" && makepkg --printsrcinfo > .SRCINFO)
fi

if command -v rpmbuild >/dev/null; then
    # libraries by the names every distribution has; what Lag brings is nobody else's business (AutoReqProv)
    cat > "$work/$name.spec" <<SPEC
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}
Name: $name
Version: $version
Release: 1
Summary: $about
License: GPL-3.0-only
URL: $site
AutoReqProv: no
Requires: libc.so.6(GLIBC_$glibc)(64bit)
$(for library in libgcc_s.so.1 libEGL.so.1 libGLESv2.so.2 libgbm.so.1 libdrm.so.2 \
    libva.so.2 libva-drm.so.2 libpipewire-0.3.so.0 libcurl.so.4 libsecret-1.so.0 libpulse.so.0 $window_rpm; do echo "Requires: $library()(64bit)"; done)
Requires: /usr/bin/pw-dump
Requires: /usr/bin/xdg-open
Requires: xdg-desktop-portal
%description
$(sed 's/^ //' <<<"$details")
%install
cp -a '$files/usr' '%{buildroot}/'
%files
%defattr(-,root,root)
/usr/bin/$name
/usr/lib/$name
/usr/share/licenses/$name
$(cd "$files" && find usr/share -type f ! -path 'usr/share/licenses/*' -printf '/%p\n')
SPEC
    rpmbuild -bb --quiet --define "_buildhost lag" --define "_topdir $work/$name-rpm" --define "_rpmdir $work/$name-rpms" "$work/$name.spec"
    cp "$work/$name"-rpms/x86_64/*.rpm "$out/"
fi
}

details=" Lag keeps the last minutes of a game or of the desktop and saves them with one
 key. It records, takes screenshots, and has a library, a player and an editor."
window_deb=", libmpv2, libfontconfig1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1,
 libxi6, libxkbcommon0, libxkbcommon-x11-0
Suggests: gnome-shell-extension-appindicator"
window_arch=" mpv fontconfig wayland libx11 libxcursor libxi libxkbcommon libxkbcommon-x11"
window_opt="
            'gnome-shell-extension-appindicator: the tray in GNOME'"
window_rpm="libmpv.so.2 libfontconfig.so.1 libwayland-client.so.0 libwayland-egl.so.1 libX11.so.6 libX11-xcb.so.1
    libXcursor.so.1 libXi.so.6 libxkbcommon.so.0 libxkbcommon-x11.so.0"
packages lag Lag "Instant replay, recording and clips"

details=" Lag CLI keeps the last minutes of a game or of the desktop and saves them with one
 key. It records, takes screenshots, manages clips and has colour themes, all in
 the terminal and without a window."
window_deb="" window_arch="" window_opt="" window_rpm=""
packages lag-cli lag-cli "Instant replay and recording in the terminal"
ls -l "$out"
