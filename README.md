# VRC-LC — VR Chat Linux Companion

A companion app for VRChat players on Linux. VRChat runs under Proton; VRC-LC reads what
the game writes inside its Proton prefix and shows where you are, who is with you and what
happened, without Wine, .NET or Electron.

**Status: early development.** Today it finds VRChat's Proton prefix, follows the newest game
log and shows the current world, instance type and players. The planned feature set covers
friends, notifications, the VR overlay and more.

## Building

You need Rust (stable) plus a few development packages. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev libxkbcommon-dev
cargo run --release -p vrc-lc
```

`cargo run -p vrclc-core --example summary` prints the same information in the terminal.

## Layout

- `crates/vrclc-core`: everything that isn't UI (Steam/Proton paths, log parsing, session tracking)
- `crates/vrclc-app`: the desktop app, built with [Slint](https://slint.dev)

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
