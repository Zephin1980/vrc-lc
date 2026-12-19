//! User settings, stored as TOML in `$XDG_CONFIG_HOME/vrc-lc/settings.toml`
//! (usually `~/.config/vrc-lc/settings.toml`).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Follow the desktop's light or dark setting.
    #[default]
    System,
    Light,
    Dark,
}

/// Which events show a desktop notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// Show them on the desktop. (VR pop-ups are `overlay.toasts`.) The types below apply
    /// to both.
    pub enabled: bool,
    pub invites: bool,
    pub invite_requests: bool,
    pub friend_requests: bool,
    /// Off by default: with many friends this gets noisy.
    pub friend_online: bool,
    pub friend_offline: bool,
    pub friendship_changes: bool,
    /// A friend joins or leaves the instance you're in (from the game log).
    pub friend_joined_instance: bool,
    pub friend_left_instance: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            invites: true,
            invite_requests: true,
            friend_requests: true,
            friend_online: false,
            friend_offline: false,
            friendship_changes: true,
            friend_joined_instance: true,
            friend_left_instance: true,
        }
    }
}

/// A saved status and message, applied with one click.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusPreset {
    /// The API's status word: "join me", "active", "ask me" or "busy".
    pub status: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub notifications: NotificationSettings,
    /// Show a tray icon and keep running (and recording history) when the window closes.
    pub run_in_tray: bool,
    /// Video links (status bar, Game Log) open in the browser without a confirmation.
    pub open_videos_directly: bool,
    /// Let a second copy of VRC-LC start. Off (the default): starting it again shows the
    /// window that's already running.
    pub allow_multiple: bool,
    pub status_presets: Vec<StatusPreset>,
    pub discord: crate::discord::DiscordSettings,
    pub overlay: crate::overlay_protocol::OverlaySettings,
    pub screenshots: ScreenshotSettings,
    pub automation: crate::automation::AutomationSettings,
    pub friends_list: crate::friends_list::FriendsListSettings,
    pub window: WindowSettings,
    pub look: LookSettings,
    /// Each table's sort, rows per page, column order and widths (UI-COMP-02).
    pub tables: std::collections::BTreeMap<String, TableLayout>,
}

/// How you've arranged one table. Columns are numbered as the table defines them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableLayout {
    pub sort: i32,
    pub ascending: bool,
    pub per_page: usize,
    /// Column numbers left to right; empty for the usual order.
    pub order: Vec<usize>,
    /// Widths you dragged columns to, by column number.
    pub widths: std::collections::BTreeMap<String, f32>,
    /// How many columns the table had when saved (0: saved before this was recorded).
    pub columns: usize,
}

impl Default for TableLayout {
    fn default() -> Self {
        Self { sort: -1, ascending: false, per_page: 20, order: Vec::new(), widths: Default::default(), columns: 0 }
    }
}

/// Theme customization (spec phase 5): accent colour, background, corners.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookSettings {
    /// `#rrggbb`, or empty for the default purple.
    pub accent: String,
    /// Dark backgrounds: 0 black, 1 dark grey, 2 midnight.
    pub background: i32,
    /// 0 rounded, 1 square.
    pub corners: i32,
}

/// Reads `#rrggbb` (or `rrggbb`) into red, green, blue.
pub fn parse_hex_color(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// The window's own state, remembered between runs (UI-SHELL-03, UI-SHELL-04).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// The page last shown ("feed", "search"…).
    pub page: String,
    pub menu_collapsed: bool,
    pub favorites_open: bool,
    pub social_open: bool,
    pub settings_open: bool,
    /// Interface zoom, 1.0 = 100%.
    pub zoom: f32,
    /// Right panel tab: 0 friends, 1 groups.
    pub panel_tab: i32,
    /// Where details open: 0 popup, 1 docked left, 2 docked right (UI-DET-01).
    pub details_dock: i32,
    /// The status bar's second clock: "UTC" or a zone name like "Asia/Tokyo".
    pub clock_zone: String,
    /// Game Log shown as a flat table instead of grouped by instance (UI-PAGE-GAMELOG-01).
    pub gamelog_table: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { page: "feed".into(), menu_collapsed: false, favorites_open: true, social_open: true, settings_open: false, zoom: 1.0, panel_tab: 0, details_dock: 0, clock_zone: "UTC".into(), gamelog_table: false }
    }
}

/// Zoom steps offered by Ctrl+plus / Ctrl+minus.
pub const ZOOM_STEPS: [f32; 9] = [0.75, 0.85, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

/// The next zoom step up (`dir` 1) or down (-1) from `zoom`; 0 resets to 100%.
pub fn zoom_step(zoom: f32, dir: i32) -> f32 {
    match dir {
        0 => 1.0,
        d if d > 0 => ZOOM_STEPS.iter().copied().find(|&z| z > zoom + 0.001).unwrap_or(2.0),
        _ => ZOOM_STEPS.iter().rev().copied().find(|&z| z < zoom - 0.001).unwrap_or(0.75),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotSettings {
    /// Write the instance and players into new screenshots.
    pub annotate: bool,
    /// Folders to check for pictures besides VRChat's own (UI-PAGE-SHOTS-01).
    pub extra_folders: Vec<String>,
}

impl Default for ScreenshotSettings {
    fn default() -> Self {
        Self { annotate: true, extra_folders: Vec::new() }
    }
}

impl Settings {
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("vrc-lc/settings.toml"))
    }

    /// Reads settings, falling back to defaults if the file is missing or unreadable.
    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        // Write to a temporary file first so a crash never leaves half a settings file.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors() {
        assert_eq!(parse_hex_color("#8b7cf6"), Some((0x8b, 0x7c, 0xf6)));
        assert_eq!(parse_hex_color("22c55e"), Some((0x22, 0xc5, 0x5e)));
        assert_eq!(parse_hex_color("#xyz"), None);
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(zoom_step(1.0, 1), 1.1);
        assert_eq!(zoom_step(1.0, -1), 0.9);
        assert_eq!(zoom_step(2.0, 1), 2.0);
        assert_eq!(zoom_step(0.75, -1), 0.75);
        assert_eq!(zoom_step(1.3, -1), 1.25);
        assert_eq!(zoom_step(1.5, 0), 1.0);
    }

    #[test]
    fn round_trip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("vrclc-settings-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        assert_eq!(Settings::load(&path), Settings::default());

        let s = Settings { theme: Theme::Dark, ..Settings::default() };
        s.save(&path).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with(r#"theme = "dark""#));
        assert_eq!(Settings::load(&path), s);

        // An older file without a [notifications] table gets the defaults for it.
        std::fs::write(&path, "theme = \"light\"").unwrap();
        assert_eq!(Settings::load(&path).notifications, NotificationSettings::default());

        // Unknown or broken values fall back to defaults instead of failing.
        std::fs::write(&path, "theme = \"purple\"").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
