//! Parsing VRChat's `output_log_*.txt` files.
//!
//! Each entry starts with a fixed-width timestamp, a level and a dash:
//!
//! ```text
//! 2026.11.03 09:29:28 Debug      -  [Behaviour] Joining wrld_…:68367~private(usr_…)~region(us)
//! ```
//!
//! Some entries continue on following lines that start with whitespace; those are skipped.
//! The formats here were taken from real logs (VRChat build 2026.4.1 under Proton). They are
//! not a stable interface, so every pattern has a test with a sample line.

use chrono::NaiveDateTime;

use crate::location::Location;

/// One log entry split into its parts.
#[derive(Debug, Clone, PartialEq)]
pub struct RawLine<'a> {
    pub time: NaiveDateTime,
    pub level: &'a str,
    pub message: &'a str,
}

/// Splits a log line into time, level and message. Continuation lines return `None`.
pub fn split_line(line: &str) -> Option<RawLine<'_>> {
    let stamp = line.get(..19)?;
    let time = NaiveDateTime::parse_from_str(stamp, "%Y.%m.%d %H:%M:%S").ok()?;
    let rest = line.get(19..)?.trim_start();
    let (level, rest) = rest.split_once(char::is_whitespace)?;
    let message = rest.trim_start().strip_prefix('-')?.trim();
    Some(RawLine { time, level, message })
}

/// Something that happened in the game.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The local player started joining an instance.
    JoiningInstance(Location),
    /// The name of the world being joined. May arrive just before or just after
    /// `JoiningInstance`.
    EnteredWorld { name: String },
    PlayerJoined { name: String, user_id: String },
    PlayerLeft { name: String, user_id: String },
    AvatarChanged { player: String, avatar: String },
    /// VRChat saved a screenshot. The path is the game's Windows path (`C:\…`).
    Screenshot { windows_path: String },
    /// A video player in the world started a video (UI-BAR-02, UI-DATA-02).
    VideoPlay { url: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimedEvent {
    pub time: NaiveDateTime,
    pub event: Event,
}

/// Parses one log line into an event, if it is one we track.
pub fn parse_line(line: &str) -> Option<TimedEvent> {
    let raw = split_line(line)?;
    if let Some(path) = raw.message.strip_prefix("[VRC Camera] Took screenshot to: ") {
        return Some(TimedEvent { time: raw.time, event: Event::Screenshot { windows_path: path.trim().to_string() } });
    }
    if let Some(url) = video_url(raw.message) {
        return Some(TimedEvent { time: raw.time, event: Event::VideoPlay { url } });
    }
    let message = raw.message.strip_prefix("[Behaviour] ")?;
    Some(TimedEvent { time: raw.time, event: parse_behaviour(message)? })
}

fn parse_behaviour(message: &str) -> Option<Event> {
    // Both lines carry the world name: "Entering Room" comes just before "Joining wrld_…",
    // "Joining or Creating Room" just after it.
    if let Some(name) = message
        .strip_prefix("Entering Room: ")
        .or_else(|| message.strip_prefix("Joining or Creating Room: "))
    {
        return Some(Event::EnteredWorld { name: name.to_string() });
    }
    if let Some(rest) = message.strip_prefix("Joining ") {
        return Location::parse(rest).map(Event::JoiningInstance);
    }
    if let Some(rest) = message.strip_prefix("OnPlayerJoined ") {
        let (name, user_id) = name_and_user_id(rest)?;
        return Some(Event::PlayerJoined { name, user_id });
    }
    // Note: "OnPlayerLeftRoom" is logged whenever *anyone* leaves (next to their
    // "OnPlayerLeft" line), so it says nothing about the local player and is ignored.
    if let Some(rest) = message.strip_prefix("OnPlayerLeft ") {
        let (name, user_id) = name_and_user_id(rest)?;
        return Some(Event::PlayerLeft { name, user_id });
    }
    if let Some(rest) = message.strip_prefix("Switching ") {
        let (player, avatar) = rest.split_once(" to avatar ")?;
        return Some(Event::AvatarChanged { player: player.to_string(), avatar: avatar.to_string() });
    }
    None
}

/// The URL in a video player's log line, unless it's one of VRChat's own menu videos.
///
/// Two players log what they open: AVPro (`[AVProVideo] Opening <url>`) and VRChat's
/// Unity player (`[Video Playback] Attempting to resolve URL '<url>'`).
fn video_url(message: &str) -> Option<String> {
    let url = if let Some(rest) = message.strip_prefix("[AVProVideo] Opening ") {
        rest.split_whitespace().next()?
    } else if let Some(rest) = message.strip_prefix("[Video Playback] Attempting to resolve URL '") {
        rest.split('\'').next()?
    } else {
        return None;
    };
    let ok = (url.starts_with("http://") || url.starts_with("https://")) && !url.contains("files.vrchat.cloud");
    ok.then(|| url.to_string())
}

/// Splits `Display Name (usr_…)`. Names can contain spaces and brackets, so split at the last ` (`.
fn name_and_user_id(rest: &str) -> Option<(String, String)> {
    let (name, tail) = rest.rsplit_once(" (")?;
    let user_id = tail.strip_suffix(')')?;
    user_id.starts_with("usr_").then(|| (name.to_string(), user_id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::Access;

    fn event(line: &str) -> Event {
        parse_line(line).expect("line should parse").event
    }

    #[test]
    fn splits_a_line() {
        let raw = split_line("2026.11.03 09:29:28 Debug      -  [Behaviour] Entering network room").unwrap();
        assert_eq!(raw.time.to_string(), "2026-11-03 09:29:28");
        assert_eq!(raw.level, "Debug");
        assert_eq!(raw.message, "[Behaviour] Entering network room");
    }

    #[test]
    fn skips_continuation_and_blank_lines() {
        assert!(split_line("    Unity Version: 6000.0.67f1-DWR").is_none());
        assert!(split_line("").is_none());
    }

    #[test]
    fn joining_an_instance() {
        let Event::JoiningInstance(loc) = event(
            "2026.11.03 09:29:28 Debug      -  [Behaviour] Joining wrld_aaaa:68367~private(usr_bbbb)~region(us)",
        ) else {
            panic!("expected JoiningInstance");
        };
        assert_eq!(loc.world_id, "wrld_aaaa");
        assert_eq!(loc.access, Access::Invite);
    }

    #[test]
    fn joining_or_creating_room_gives_the_world_name() {
        assert_eq!(
            event("2026.11.03 09:29:28 Debug      -  [Behaviour] Joining or Creating Room: Test World"),
            Event::EnteredWorld { name: "Test World".into() }
        );
    }

    #[test]
    fn world_name() {
        assert_eq!(
            event("2026.11.03 09:29:28 Debug      -  [Behaviour] Entering Room: Test World ǃ"),
            Event::EnteredWorld { name: "Test World ǃ".into() }
        );
    }

    #[test]
    fn players_joining_and_leaving() {
        assert_eq!(
            event("2026.11.03 09:29:39 Debug      -  [Behaviour] OnPlayerJoined Some (Body) (usr_1234)"),
            Event::PlayerJoined { name: "Some (Body)".into(), user_id: "usr_1234".into() }
        );
        assert_eq!(
            event("2026.11.03 09:40:00 Debug      -  [Behaviour] OnPlayerLeft Some Body (usr_1234)"),
            Event::PlayerLeft { name: "Some Body".into(), user_id: "usr_1234".into() }
        );
        assert!(parse_line("2026.11.03 09:29:39 Debug      -  [Behaviour] OnPlayerJoinComplete Some Body").is_none());
        assert!(parse_line("2026.11.04 21:05:27 Debug      -  [Behaviour] OnPlayerLeftRoom").is_none(), "logged for anyone leaving");
    }

    #[test]
    fn screenshot() {
        assert_eq!(
            event(r"2026.11.04 21:51:11 Debug      -  [VRC Camera] Took screenshot to: C:\users\steamuser\Pictures\VRChat\2026-11\VRChat_2026-11-04_21-51-11.431_1920x1080.png"),
            Event::Screenshot { windows_path: r"C:\users\steamuser\Pictures\VRChat\2026-11\VRChat_2026-11-04_21-51-11.431_1920x1080.png".into() }
        );
    }

    #[test]
    fn avatar_change() {
        assert_eq!(
            event("2026.11.03 09:29:38 Debug      -  [Behaviour] Switching Some Body to avatar Retro Look"),
            Event::AvatarChanged { player: "Some Body".into(), avatar: "Retro Look".into() }
        );
        assert_eq!(
            event("2026.11.30 18:50:02 Debug      -  [AVProVideo] Opening https://www.example.com/live/dj (offset 0) with API MediaFoundation"),
            Event::VideoPlay { url: "https://www.example.com/live/dj".into() }
        );
        assert_eq!(
            event("2026.11.30 18:51:02 Debug      -  [Video Playback] Attempting to resolve URL 'https://youtu.be/abc'"),
            Event::VideoPlay { url: "https://youtu.be/abc".into() }
        );
        assert!(parse_line("2026.11.30 16:49:31 Debug      -  [AVProVideo] Opening https://files.vrchat.cloud/hls/file_x/1/Gifting-6.m3u8").is_none(), "menu video");
        assert_eq!(
            Event::AvatarChanged { player: "x".into(), avatar: "y".into() },
            Event::AvatarChanged { player: "x".into(), avatar: "y".into() }
        );
    }
}
