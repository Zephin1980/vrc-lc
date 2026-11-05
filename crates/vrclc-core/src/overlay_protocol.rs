//! Messages from the desktop app to the VR overlay program (`vrc-lc-overlay`), sent as
//! one JSON object per line on the overlay's standard input.

use serde::{Deserialize, Serialize};

/// Which hand the wrist panel sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hand {
    #[default]
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayMessage {
    /// Where you are, for the panel's header.
    Where { world: String, details: String },
    /// A line for the panel's feed, newest last.
    Feed { time: String, text: String },
    /// A pop-up in front of you for a few seconds.
    Toast { title: String, body: String },
    /// Display settings.
    Settings { hand: Hand, toasts: bool, panel: bool },
}

impl OverlayMessage {
    pub fn to_line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("messages serialize");
        s.push('\n');
        s
    }

    pub fn from_line(line: &str) -> Option<OverlayMessage> {
        serde_json::from_str(line.trim()).ok()
    }
}

/// Overlay settings in settings.toml.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    /// Start the overlay whenever SteamVR runs.
    pub enabled: bool,
    pub hand: Hand,
    /// The wrist panel with your world and the feed.
    pub panel: bool,
    /// Pop-ups in front of you for invites and friend requests.
    pub toasts: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self { enabled: true, hand: Hand::Left, panel: true, toasts: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_as_lines() {
        let msgs = [
            OverlayMessage::Where { world: "Cozy Cabin".into(), details: "Friends+ · 7 here".into() },
            OverlayMessage::Feed { time: "21:05".into(), text: "Ann joined".into() },
            OverlayMessage::Toast { title: "Ann invited you".into(), body: "to Cozy Cabin".into() },
            OverlayMessage::Settings { hand: Hand::Right, toasts: false, panel: true },
        ];
        for m in msgs {
            let line = m.to_line();
            assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
            assert_eq!(OverlayMessage::from_line(&line), Some(m));
        }
        assert_eq!(OverlayMessage::from_line("garbage"), None);
    }
}
