#!/bin/sh
# Builds the Arch package in a throwaway Arch container (works from any distro with
# Docker or Podman). The package lands in dist/.
set -eu
cd "$(dirname "$0")/../.."
VER=$(sed -n 's/^pkgver=//p' packaging/arch/PKGBUILD)
ENGINE=$(command -v podman || command -v docker)
# Not /tmp: the Rust build inside needs a few GB.
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/vrc-lc-build"
mkdir -p "$CACHE"
WORK=$(mktemp -d "$CACHE/arch.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
cp packaging/arch/PKGBUILD "$WORK/"
git archive --format=tar.gz --prefix="vrc-lc-$VER/" -o "$WORK/vrc-lc-$VER.tar.gz" HEAD
mkdir -p dist
"$ENGINE" run --rm -v "$WORK:/build" -v "$PWD/dist:/out" archlinux:latest bash -euc '
    source /build/PKGBUILD
    pacman -Syu --noconfirm --needed base-devel git "${depends[@]}" "${makedepends[@]}" >/dev/null
    useradd -m builder
    chown -R builder /build
    su builder -c "cd /build && makepkg --nodeps --noconfirm"
    cp /build/*.pkg.tar.zst /out/
    chown '"$(id -u):$(id -g)"' /out/*.pkg.tar.zst
'
ls -l dist/*.pkg.tar.zst
