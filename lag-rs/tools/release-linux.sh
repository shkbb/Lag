#!/usr/bin/env bash
# Lag for every distribution since Debian 12: a release build made inside Debian 12 (glibc 2.36, mpv 0.35), because a
# program runs on the glibc it was linked with and on newer ones, never on older ones. Then tools/package-linux.sh.
#   bash lag-rs/tools/release-linux.sh <output folder>
# No root is needed. The first run downloads Debian's own packages from deb.debian.org into ~/.cache/lag-base (1.6 GB
# unpacked) and changes nothing else on this system. CARGO_BUILD_JOBS limits the build as usual.
set -euo pipefail
repo="$(realpath "$(dirname "$0")/../..")"
out="$(realpath -m "${1:?output folder}")"
cache="${XDG_CACHE_HOME:-$HOME/.cache}"
base="$cache/lag-base"
root="$base/debian12"
export CARGO_TARGET_DIR="$cache/lag-linux-base"
mkdir -p "$base"/{dl,tools,deb} "$CARGO_TARGET_DIR"

# a root of our own: only this user's files are touched
inside() {
    unshare --map-auto --map-root-user -m -p -f bash -euc '
        root=$1 repo=$2 home=$3; shift 3
        mkdir -p "$root/dev" "$root/proc" "$root$repo" "$root$home" "$root/home/lag"
        mount --rbind /dev "$root/dev"; mount -t proc proc "$root/proc"
        mount --rbind "$home" "$root$home"; mount --rbind "$home" "$root/home/lag"; mount --rbind "$repo" "$root$repo"
        exec chroot "$root" /usr/bin/env -i LANG=C.UTF-8 PATH=/usr/sbin:/usr/bin:/sbin:/bin "$@"
    ' inside "$root" "$repo" "$HOME" "$@"
}

if [ ! -e "$base/ok" ]; then
    pool=https://deb.debian.org/debian/pool/main/d
    for deb in debootstrap/debootstrap_1.0.145_all.deb debian-archive-keyring/debian-archive-keyring_2025.1_all.deb; do
        file="$base/dl/$(basename "$deb")"
        curl -sSfL --retry 8 --retry-all-errors -o "$file" "$pool/$deb"
        bsdtar -xOf "$file" 'data.tar.*' | bsdtar -xf - -C "$base/tools"
    done
    keys="$(ls "$base"/tools/usr/share/keyrings/debian-archive-keyring.* | head -1)"
    [ ! -e "$root" ] || unshare --map-auto --map-root-user rm -rf "$root"
    # `container=`: debootstrap then makes no device files, which only a real root may
    container=mmdebstrap-unshare DEBOOTSTRAP_DIR="$base/tools/usr/share/debootstrap" \
        unshare --map-auto --map-root-user -m -p -f --mount-proc bash "$base/tools/usr/sbin/debootstrap" \
        --keyring="$keys" --arch=amd64 --variant=minbase --cache-dir="$base/deb" \
        --include=gcc,g++,libc6-dev,pkg-config,make,binutils,ca-certificates \
        bookworm "$root" https://deb.debian.org/debian
    unshare --map-auto --map-root-user cp /etc/resolv.conf "$root/etc/resolv.conf"
    inside DEBIAN_FRONTEND=noninteractive bash -euc '
        apt="apt-get -o APT::Sandbox::User=root -o Acquire::Retries=8"
        $apt update; $apt install -yq --no-install-recommends libfontconfig-dev libmpv-dev'
    touch "$base/ok"
fi

ffmpeg="${LAG_FFMPEG_DIR:-$(bash "$repo/lag-rs/tools/ffmpeg-linux.sh")}"
rust="$(dirname "$(dirname "$(rustup which rustc)")")"
# rustc writes the paths of the sources into the program (for the texts of panics): the build sees this user's folder as
# /home/lag, so that nobody's name gets into a package
neutral() { printf '%s' "${1/#"$HOME"//home/lag}"; }
inside HOME=/home/lag PATH="$(neutral "$rust")/bin:/usr/bin:/bin" CARGO_TARGET_DIR="$(neutral "$CARGO_TARGET_DIR")" CARGO_TERM_COLOR=never \
    CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE:-false}" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$(nproc)}" \
    LAG_FFMPEG_DIR="$(neutral "$ffmpeg")" LD_LIBRARY_PATH="$(neutral "$ffmpeg")/lib" \
    bash -euc "cd '$repo/lag-rs' && cargo build --release --locked -p lag-app -p lag-cli"
for program in Lag lag-cli; do
    if strings -a "$CARGO_TARGET_DIR/release/$program" | grep -F "$HOME" | head -3 | grep .; then
        echo "$program contains the path of this user's folder" >&2
        exit 1
    fi
done

newest="$(objdump -T "$CARGO_TARGET_DIR"/release/{Lag,lag-cli} | grep -oE 'GLIBC_2\.[0-9]+' | sort -Vu | tail -1)"
echo "needs $newest"
[ "$(printf '%s\n' "$newest" GLIBC_2.36 | sort -V | tail -1)" = GLIBC_2.36 ]
# Debian's rpmbuild makes the .rpm; the work goes where the inner root sees it
[ -e "$root/usr/bin/rpmbuild" ] || inside DEBIAN_FRONTEND=noninteractive apt-get -o APT::Sandbox::User=root \
    -o Acquire::Retries=8 install -yq --no-install-recommends rpm
rpmbuild() { inside HOME="$HOME" rpmbuild "$@"; }
export -f inside rpmbuild
export root repo
mkdir -p "$base/tmp"
TMPDIR="$base/tmp" LAG_FFMPEG_DIR="$ffmpeg" bash "$repo/lag-rs/tools/package-linux.sh" "$out"
