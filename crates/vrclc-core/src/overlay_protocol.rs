//! Messages between the desktop app and the VR overlay program (`vrc-lc-overlay`), one
//! JSON object per line: app to overlay on its standard input, overlay to app on its
//! standard output.

use serde::{Deserialize, Serialize};

use crate::settings::NotificationSettings;

/// A 3x4 row-major pose (rotation and translation in metres), as OpenVR uses.
pub type Transform = [[f32; 4]; 3];

/// Where pop-ups appear in your view. `Custom` (dragging pop-ups) was dropped; old settings
/// that still say it are read as Bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastSpot {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    #[default]
    Bottom,
    BottomRight,
    Custom,
}

impl ToastSpot {
    /// In reading order (a 3x3 grid).
    pub const ALL: [ToastSpot; 9] = [
        ToastSpot::TopLeft,
        ToastSpot::Top,
        ToastSpot::TopRight,
        ToastSpot::Left,
        ToastSpot::Center,
        ToastSpot::Right,
        ToastSpot::BottomLeft,
        ToastSpot::Bottom,
        ToastSpot::BottomRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ToastSpot::TopLeft => "Top left",
            ToastSpot::Top => "Top centre",
            ToastSpot::TopRight => "Top right",
            ToastSpot::Left => "Middle left",
            ToastSpot::Center => "Centre",
            ToastSpot::Right => "Middle right",
            ToastSpot::BottomLeft => "Bottom left",
            ToastSpot::Bottom => "Bottom centre",
            ToastSpot::BottomRight => "Bottom right",
            ToastSpot::Custom => "Bottom centre",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(7)
    }

    pub fn from_index(i: usize) -> ToastSpot {
        Self::ALL.get(i).copied().unwrap_or_default()
    }

    /// Where in your view a preset sits, in metres from your eyes (x right, y up, z ahead
    /// is negative).
    pub fn offset(self) -> (f32, f32, f32) {
        let i = self.index();
        let x = [-0.32, 0.0, 0.32][i % 3];
        let y = [0.22, 0.0, -0.25][i / 3];
        (x, y, -0.9)
    }
}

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
    /// Settings: the overlay's own, and the notification types (shown in VR's settings view).
    Settings { overlay: OverlaySettings, notifications: NotificationSettings },
    /// Start or stop placement mode (moving the panel and pop-ups by grabbing them).
    Adjust { on: bool },
}

/// Messages from the overlay back to the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayEvent {
    /// Settings changed in VR (moved something, or used the settings view): save these.
    Changed { overlay: OverlaySettings, notifications: NotificationSettings },
    /// Placement mode started or ended in VR.
    Adjusting { on: bool },
}

impl OverlayEvent {
    pub fn to_line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("events serialize");
        s.push('\n');
        s
    }

    pub fn from_line(line: &str) -> Option<OverlayEvent> {
        serde_json::from_str(line.trim()).ok()
    }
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    /// Start the overlay whenever SteamVR (or an OpenXR runtime: Monado, WiVRn) runs.
    pub enabled: bool,
    pub hand: Hand,
    /// The wrist panel with your world and the feed.
    pub panel: bool,
    /// Notifications as pop-ups in VR (the types are `notifications`' switches).
    pub toasts: bool,
    /// The wrist panel turned like a watch face (text along the forearm, toward the fingers)
    /// instead of lying across the wrist.
    pub watch: bool,
    /// Where you moved the wrist panel, relative to the LEFT controller (mirrored for the
    /// right hand). `None`: the default spot on top of the wrist for the chosen style.
    pub panel_pose: Option<Transform>,
    pub toast_spot: ToastSpot,
    /// Unused: where pop-ups were dragged to, back when they could be. Kept so old settings load.
    pub toast_pose: Option<Transform>,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self { enabled: true, hand: Hand::Left, panel: true, toasts: true, watch: false, panel_pose: None, toast_spot: ToastSpot::Bottom, toast_pose: None }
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
            OverlayMessage::Settings {
                overlay: OverlaySettings { hand: Hand::Right, toasts: false, panel_pose: Some([[1.0, 0.0, 0.0, 0.1], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.2]]), ..Default::default() },
                notifications: NotificationSettings::default(),
            },
            OverlayMessage::Adjust { on: true },
        ];
        for m in msgs {
            let line = m.to_line();
            assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
            assert_eq!(OverlayMessage::from_line(&line), Some(m));
        }
        assert_eq!(OverlayMessage::from_line("garbage"), None);
        let ev = OverlayEvent::Changed { overlay: OverlaySettings { toast_spot: ToastSpot::TopRight, ..Default::default() }, notifications: NotificationSettings::default() };
        assert_eq!(OverlayEvent::from_line(&ev.to_line()), Some(ev));
    }

    #[test]
    fn spots() {
        assert_eq!(ToastSpot::default(), ToastSpot::Bottom);
        for (i, s) in ToastSpot::ALL.iter().enumerate() {
            assert_eq!(ToastSpot::from_index(i), *s);
        }
        assert_eq!(ToastSpot::Bottom.offset(), (0.0, -0.25, -0.9));
        assert_eq!(ToastSpot::Custom.offset(), ToastSpot::Bottom.offset());
        assert_eq!(ToastSpot::Custom.index(), ToastSpot::Bottom.index());
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let s = crate::Settings { overlay: OverlaySettings { panel_pose: Some([[1.0, 0.0, 0.0, 0.1], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.2]]), ..Default::default() }, ..Default::default() };
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<crate::Settings>(&text).unwrap().overlay, s.overlay);
    }
}
