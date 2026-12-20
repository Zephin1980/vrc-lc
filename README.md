# VRC-LC — VR Chat Linux Companion

> **Inspired by [VRCX](https://github.com/vrcx-team/VRCX).** VRC-LC's layout and workflow take
> their cue from VRCX, the popular VRChat companion app. VRC-LC is an independent project written
> from scratch in Rust: no VRCX code, styles or assets are used, and it is not affiliated with or
> endorsed by the VRCX team.
>
> **Built with AI.** VRC-LC is developed spec-first: the features, design decisions, testing and
> review come from the maintainer, and are written down as requirements in
> [docs/SPEC.md](docs/SPEC.md). The specification text and most of the code were written by an
> AI coding assistant (Anthropic's Claude, through Claude Code) working from those requirements.
> Commits it wrote carry a `Co-Authored-By: Claude` line.

A companion app for VRChat players on Linux. VRChat runs under Proton; VRC-LC reads what
the game writes inside its Proton prefix and shows where you are, who is with you and what
happened, without Wine, .NET or Electron.

**Status: beta.** Working today:

- finds VRChat's Proton prefix and imports every game log into a local history database
  (VRChat deletes its own logs quickly), then follows the live log
- the current or last world, instance type and players, plus a game-log feed
- signing in to VRChat (with authenticator, email or recovery codes), kept in the system keyring
- a live friends list and a feed of friends coming online, moving and inviting you
- profiles, search, world pages with live instances, joining and starting instances
- favorites, your avatars, saved invite messages, status presets
- groups: join, leave and request, members and bans, and running a group you manage (info,
  pictures, announcements, posts, events, roles, join requests)
- notifications with read/unread, a details window and answers from the app
- copy and paste on names, places and messages, plus bio links shown as site icons
- Discord Rich Presence (with your own Discord application ID)
- a VR overlay: a wrist panel with your world and recent events, and pop-ups for invites, in
  SteamVR or (experimental) on Monado, Envision and WiVRn through OpenXR
- light, dark or system theme

Still to come: image uploads, translations, dashboards and more.

## Building

VRC-LC builds on any x86_64 Linux distro. You need:

| What | Why | Usually packaged as |
|---|---|---|
| Rust 1.92 or newer (`cargo`, `rustc`) | the app itself | `rust` / `cargo`, or [rustup](https://rustup.rs) |
| C and C++ compiler, `make` | the bundled OpenVR and SQLite libraries | `gcc` + `g++`, `base-devel`, `build-essential` |
| CMake | building OpenVR | `cmake` |
| Clang and libclang | generating OpenVR's Rust bindings | `clang` (plus `libclang-dev` / `clang-devel` on some distros) |
| pkg-config | finding fontconfig | `pkgconf` / `pkg-config` |
| fontconfig headers | text rendering | `fontconfig`, `libfontconfig-dev`, `fontconfig-devel` |
| git | getting the source | `git` |

Nothing else is needed at build time. The window loads Wayland, X11, xkbcommon and OpenGL
when it starts, and every desktop has those.

**Rust:** use your distro's package if it is 1.92 or newer (`rustc --version`). Otherwise,
or if you're not sure, install it with rustup, which works on every distro and doesn't touch
system packages:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**The rest, on the major distros:**

```sh
# Arch, Manjaro, EndeavourOS, CachyOS (Rust from the repos is current)
sudo pacman -S --needed base-devel git rust cmake clang pkgconf fontconfig

# Debian, Ubuntu, Mint, Pop!_OS (repo Rust is usually too old: use rustup)
sudo apt install build-essential git curl pkg-config cmake clang libclang-dev libfontconfig-dev

# Fedora, Nobara, Bazzite (in a toolbox)
sudo dnf install gcc gcc-c++ make git rust cargo cmake clang clang-devel pkgconf-pkg-config fontconfig-devel

# openSUSE Tumbleweed
sudo zypper install gcc gcc-c++ make git rust cargo cmake clang clang-devel pkg-config fontconfig-devel
```

On other distros, install the equivalents from the table above. On immutable systems
(SteamOS, Bazzite, Silverblue), build inside a Distrobox or Toolbox container, or use the
AppImage or Flatpak from the Releases page.

Then build and run:

```sh
git clone https://github.com/Zephin1980/vrc-lc.git
cd vrc-lc
cargo build --release && ./target/release/vrc-lc
```

This builds two programs: `vrc-lc`, the desktop app, and `vrc-lc-overlay`, the VR overlay,
which the app starts by itself while SteamVR, Monado or WiVRn runs (Settings > VR overlay).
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
- `crates/vrclc-overlay`: the VR overlay (uses Valve's OpenVR SDK, BSD-3-Clause, and the
  `openxr` crate, MIT/Apache-2.0)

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

VRC-LC is free software under the [GNU General Public License v3.0 or later](LICENSE).

VRC-LC's interface is made with [Slint](https://slint.dev) (Made with Slint), used under the
Slint Royalty-free Desktop, Mobile, and Web Applications License; Settings > About shows the
Slint notice.
