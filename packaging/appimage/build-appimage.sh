#!/bin/sh
# Builds dist/VRC-LC-<version>-x86_64.AppImage from a release build. Downloads appimagetool
# into ~/.cache/vrc-lc-build the first time. Runs on systems with the same or newer glibc
# than the build machine, so build on the oldest system you want to support.
set -eu
cd "$(dirname "$0")/../.."
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TOOLS="${XDG_CACHE_HOME:-$HOME/.cache}/vrc-lc-build"
TOOL="$TOOLS/appimagetool-x86_64.AppImage"
if [ ! -x "$TOOL" ]; then
    mkdir -p "$TOOLS"
    curl -fL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$TOOL"
fi
cargo build --release --workspace
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT
APP="$DIR/VRC-LC.AppDir"
# The app looks for vrc-lc-overlay next to itself.
install -Dm755 target/release/vrc-lc "$APP/usr/bin/vrc-lc"
install -Dm755 target/release/vrc-lc-overlay "$APP/usr/bin/vrc-lc-overlay"
strip "$APP/usr/bin/vrc-lc" "$APP/usr/bin/vrc-lc-overlay"
install -Dm644 packaging/vrc-lc.desktop "$APP/usr/share/applications/vrc-lc.desktop"
install -Dm644 packaging/vrc-lc.svg "$APP/usr/share/icons/hicolor/scalable/apps/vrc-lc.svg"
cp packaging/vrc-lc.desktop packaging/vrc-lc.svg "$APP/"
ln -s vrc-lc.svg "$APP/.DirIcon"
ln -s usr/bin/vrc-lc "$APP/AppRun"
mkdir -p dist
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APP" "dist/VRC-LC-$VER-x86_64.AppImage"
ls -l dist/*.AppImage
