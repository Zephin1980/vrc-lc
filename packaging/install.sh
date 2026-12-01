#!/bin/sh
# Builds VRC-LC and installs it for the current user (no root needed).
#   packaging/install.sh             build and install into ~/.local
#   packaging/install.sh --uninstall remove it again (your settings and history stay)
# Set PREFIX to install somewhere else.
set -eu
cd "$(dirname "$0")/.."
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin"
APPS="$PREFIX/share/applications"
ICONS="$PREFIX/share/icons/hicolor/scalable/apps"

refresh() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$APPS" || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
    # Plasma keeps its own icon cache and menu database.
    rm -f "${XDG_CACHE_HOME:-$HOME/.cache}/icon-cache.kcache"
    for k in kbuildsycoca6 kbuildsycoca5; do command -v $k >/dev/null 2>&1 && { $k >/dev/null 2>&1 || true; break; }; done
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN/vrc-lc" "$BIN/vrc-lc-overlay" "$APPS/vrc-lc.desktop" "$ICONS/vrc-lc.svg"
    refresh
    echo "VRC-LC removed. Settings and history are still in ~/.config/vrc-lc and ~/.local/share/vrc-lc."
    exit 0
fi

cargo build --release --workspace
# The app looks for vrc-lc-overlay next to itself, so both go in the same folder.
install -Dm755 target/release/vrc-lc "$BIN/vrc-lc"
install -Dm755 target/release/vrc-lc-overlay "$BIN/vrc-lc-overlay"
install -Dm644 packaging/vrc-lc.desktop "$APPS/vrc-lc.desktop"
install -Dm644 packaging/vrc-lc.svg "$ICONS/vrc-lc.svg"
refresh
echo "VRC-LC installed to $BIN. It's in your app menu; or run: vrc-lc"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "Note: $BIN isn't on your PATH, so start it from the app menu." ;; esac
