# VRC-LC developer handoff

Notes for picking development back up. `docs/SPEC.md` is the source of truth for the interface
(requirement IDs, build status in section 9a, open questions, decisions log); README.md is for
users. Last updated 2026-12-14.

## State

- Version 0.1.0-alpha.2 is the latest release. `main` has newer work since (see SPEC 9a,
  round 3) that hasn't been released.
- Features built but not yet tried against the real VRChat account are listed in SPEC 9a.

## Build, test, install

    cargo build --release --bin vrc-lc
    cargo test --workspace
    ./packaging/install.sh                  # installs for this user (~/.local/bin + launcher)
    ./target/release/vrc-lc --screenshot out.png --tab N [--dark]   # offscreen render

- The package is `vrclc-app`, but build it with `--bin vrc-lc`.
- **Never run `vrc-lc` without `--screenshot`.** It has no `--help`; any other call starts
  the real app and signs in. The screenshot flags are in `crates/vrclc-app/src/screenshot.rs`.
- VRC-LC is single-instance: after an install, quit it from the tray and relaunch to load the
  new build.
- Errors and logs: `~/.local/state/vrc-lc/vrc-lc.log`.
- Slint prints about 40 binding-loop and `viewport-height` deprecation warnings that predate
  current work; compare counts before and after a change.

## Layout

| Path | Role |
|---|---|
| `crates/vrclc-core` | Logs, history (SQLite), VRChat API client, live pipeline, account task |
| `crates/vrclc-app` | Slint UI (`ui/*.slint`) and its Rust glue (`src/*_ui.rs`), tray, notifications |
| `crates/vrclc-overlay` | SteamVR wrist panel and toasts (separate binary, started only when SteamVR runs) |
| `docs/SPEC.md` | Interface spec |
| `packaging/` | install.sh, deb, Arch, AppImage, Flatpak |
| `.github/workflows/release.yml` | Builds all packages when a `v*` tag is pushed |

## Working rules

- **Clean room:** never read or port VRCX source, stylesheets, assets or database files. Use
  only screenshots, public descriptions and the community VRChat API documentation.
- Every interface change names its SPEC requirement IDs in the commit message; scope changes go
  into SPEC.md first.
- Reference screenshots and raw feedback notes are git-ignored. Never commit them or quote
  other players' names from them.
- Don't use the owner's VRChat session for testing; ask before trying unverified API calls on
  the real account. Don't launch SteamVR. No windows on the desktop unless asked; offscreen
  renders are fine.
- Commit freely; push and release only when asked.

## Releasing

1. Bump the version in `Cargo.toml` and the crate `Cargo.toml` files, and `pkgver` in
   `packaging/arch/PKGBUILD`.
2. Write `.github/release-notes/v<version>.md`.
3. Commit, tag `v<version>`, push the tag. Tags containing "-" become pre-releases. Rename
   the release title to the "VRC-LC 0.1.0 alpha N" style if CI names it differently.

## Known loose ends

- AppImage build warns about the `.DirIcon` symlink (`packaging/appimage/build-appimage.sh`).
- Deferred: caching friends data for an instant launch; VR button-press testing.
- Gaps against the spec: listed in SPEC 9a.
