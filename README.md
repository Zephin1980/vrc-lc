# VRC-LC — VR Chat Linux Companion

A companion app for VRChat players on Linux. VRChat runs under Proton; VRC-LC reads what
the game writes inside its Proton prefix and shows where you are, who is with you and what
happened, without Wine, .NET or Electron.

**Status: alpha.** Working today:

- finds VRChat's Proton prefix and imports every game log into a local history database
  (VRChat deletes its own logs quickly), then follows the live log
- the current or last world, instance type and players, plus a game-log feed
- signing in to VRChat (with authenticator, email or recovery codes), kept in the system keyring
- a live friends list and a feed of friends coming online, moving and inviting you
- profiles, search, world pages with live instances, joining and starting instances
- favorites, your avatars, groups (with ban-list import), saved invite messages, status presets
- Discord Rich Presence (with your own Discord application ID)
- a SteamVR overlay: a wrist panel with your world and recent events, and pop-ups for invites
- light, dark or system theme

Still to come: image uploads, translations, dashboards and more.

## Building

You need **Rust 1.92 or newer**, a C/C++ compiler, CMake and Clang (for the bundled OpenVR
library), pkg-config and the fontconfig headers. The other libraries the window needs
(Wayland, X11, xkbcommon, OpenGL) are loaded at run time, so no headers are needed for them.

If your distro's Rust is older than 1.92 (Debian 13 ships 1.85), install it with
[rustup](https://rustup.rs) instead:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**Arch Linux** (and Manjaro, EndeavourOS, CachyOS):

```sh
sudo pacman -S --needed base-devel git rust cmake clang pkgconf fontconfig
```

**Debian / Ubuntu** (and Mint, Pop!_OS), plus Rust from rustup:

```sh
sudo apt install build-essential git curl pkg-config cmake clang libclang-dev libfontconfig-dev
```

**Fedora**:

```sh
sudo dnf install gcc gcc-c++ make git rust cargo cmake clang clang-devel pkgconf-pkg-config fontconfig-devel
```

**openSUSE Tumbleweed**:

```sh
sudo zypper install gcc gcc-c++ make git rust cargo cmake clang clang-devel pkg-config fontconfig-devel
```

Then build and run:

```sh
git clone https://github.com/Zephin1980/vrc-lc.git
cd vrc-lc
cargo build --release && ./target/release/vrc-lc
```

This builds two programs: `vrc-lc`, the desktop app, and `vrc-lc-overlay`, the SteamVR overlay,
which the app starts by itself while SteamVR runs (Settings > VR overlay).
`vrc-lc-overlay --render-sample <dir>` draws the overlay with sample data into PNG files,
without VR.

### Installing

`packaging/install.sh` builds VRC-LC and installs it for your user only, with no root
needed: both programs go into `~/.local/bin`, and an app-menu entry and icon are added
(set `PREFIX` to install elsewhere). Run it again after pulling changes to update.
`packaging/install.sh --uninstall` removes it and keeps your settings and history.

### Packages

Ready-made packages are on the [Releases](https://github.com/Zephin1980/vrc-lc/releases) page.
To build them yourself (each puts its file in `dist/`):

| Package | Script | Also needs |
|---|---|---|
| Debian `.deb` | `packaging/deb/build-deb.sh` | `dpkg-dev`; run on the oldest Debian/Ubuntu you want to support |
| Arch `.pkg.tar.zst` | `packaging/arch/build-pkg.sh` | Docker or Podman (builds in an Arch container). On Arch you can instead run `makepkg -si` in `packaging/arch` with a `git archive` tarball next to the PKGBUILD |
| AppImage | `packaging/appimage/build-appimage.sh` | `curl` (downloads appimagetool once) |
| Flatpak bundle | `packaging/flatpak/build-flatpak.sh` | `flatpak` and `flatpak-builder` (installs the freedesktop 25.08 SDK for your user once) |

`cargo run -p vrclc-core --example summary` prints what VRC-LC reads from your logs in the
terminal. `vrc-lc --screenshot out.png [--tab N] [--dark]` renders the window offscreen with
sample data, for checking layouts without opening a window.

## Layout

- `crates/vrclc-core`: everything that isn't UI (Steam/Proton paths, log parsing, session tracking)
- `crates/vrclc-app`: the desktop app, built with [Slint](https://slint.dev)
- `crates/vrclc-overlay`: the SteamVR overlay (uses Valve's OpenVR SDK, BSD-3-Clause)

## Specification

Interface work follows [docs/SPEC.md](docs/SPEC.md): numbered requirements with acceptance
criteria, build phases and open questions. Commits name the requirement IDs they implement.

## Clean-room implementation

VRC-LC is written from scratch. Its behaviour is based on public descriptions of what VRChat
companion apps do, the community VRChat API documentation, and the files VRChat itself writes.
It contains no code from other companion apps.

## Not affiliated with VRChat

VRC-LC is not endorsed by VRChat and does not reflect the views or opinions of VRChat or anyone
officially involved in producing or managing VRChat properties. VRChat and all associated
properties are trademarks or registered trademarks of VRChat Inc.

VRC-LC does not modify the game. It reads the game's own log files and, in later versions,
uses the VRChat API the way the website does.

## License

Not chosen yet.

VRC-LC's interface is made with [Slint](https://slint.dev) (Made with Slint), used under the
Slint Royalty-free Desktop, Mobile, and Web Applications License; Settings > About shows the
Slint notice.
