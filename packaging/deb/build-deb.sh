#!/bin/sh
# Builds a .deb for Debian (and Ubuntu) on the machine it runs on: run it on the oldest
# release you want to support. Needs cargo, cmake, clang and dpkg-dev. Output in dist/.
set -eu
cd "$(dirname "$0")/../.."
# Cargo's 0.1.0-alpha.1 becomes 0.1.0~alpha1 (sorts before 0.1.0 in apt).
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1 | sed 's/-/~/; s/\.\([0-9]*\)$/\1/')
ARCH=$(dpkg --print-architecture)
cargo build --release --workspace
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
PKG="$STAGE/vrc-lc"
# The app looks for vrc-lc-overlay next to itself.
install -Dm755 target/release/vrc-lc "$PKG/usr/bin/vrc-lc"
install -Dm755 target/release/vrc-lc-overlay "$PKG/usr/bin/vrc-lc-overlay"
strip "$PKG/usr/bin/vrc-lc" "$PKG/usr/bin/vrc-lc-overlay"
install -Dm644 packaging/vrc-lc.desktop "$PKG/usr/share/applications/vrc-lc.desktop"
install -Dm644 packaging/vrc-lc.svg "$PKG/usr/share/icons/hicolor/scalable/apps/vrc-lc.svg"
install -Dm644 README.md "$PKG/usr/share/doc/vrc-lc/README.md"
# Libraries the programs link to, plus the ones the window toolkit loads at run time.
mkdir -p "$STAGE/debian" && echo "Source: vrc-lc" > "$STAGE/debian/control"
LINKED=$(cd "$STAGE" && dpkg-shlibdeps -O vrc-lc/usr/bin/vrc-lc vrc-lc/usr/bin/vrc-lc-overlay | sed 's/^shlibs:Depends=//')
RUNTIME="libxkbcommon0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libx11-6, libxcursor1, libxi6, libxrandr2, libegl1, libgl1"
mkdir -p "$PKG/DEBIAN"
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: vrc-lc
Version: $VER
Architecture: $ARCH
Maintainer: Zephin1980 <50500839+Zephin1980@users.noreply.github.com>
Depends: $LINKED, $RUNTIME
Recommends: gnome-keyring | kwalletmanager
Suggests: libopenxr-loader1
Section: misc
Priority: optional
Installed-Size: $(du -sk "$PKG/usr" | cut -f1)
Description: VR Chat Linux Companion
 Friends, instance history, notifications and a SteamVR overlay for VRChat
 running under Proton. Not affiliated with VRChat Inc.
CONTROL
mkdir -p dist
dpkg-deb --root-owner-group --build "$PKG" "dist/vrc-lc_${VER}_${ARCH}.deb"
ls -l dist/*.deb
