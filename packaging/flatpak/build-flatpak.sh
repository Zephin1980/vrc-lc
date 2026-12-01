#!/bin/sh
# Builds dist/VRC-LC-<version>.flatpak (a single-file bundle). Installs the freedesktop
# 25.08 SDK for this user from Flathub the first time.
set -eu
cd "$(dirname "$0")/../.."
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ID=io.github.Zephin1980.VRCLC
cargo build --release --workspace
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
WORK="${XDG_CACHE_HOME:-$HOME/.cache}/vrc-lc-build/flatpak"
mkdir -p "$WORK" dist
flatpak-builder --user --force-clean --install-deps-from=flathub --state-dir="$WORK/state" \
    --repo="$WORK/repo" "$WORK/build" packaging/flatpak/$ID.yml
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$WORK/repo" "dist/VRC-LC-$VER.flatpak" $ID
ls -l dist/*.flatpak
