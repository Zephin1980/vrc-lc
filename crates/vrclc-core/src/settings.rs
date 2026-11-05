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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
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
    fn round_trip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("vrclc-settings-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        assert_eq!(Settings::load(&path), Settings::default());

        let s = Settings { theme: Theme::Dark };
        s.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), r#"theme = "dark""#);
        assert_eq!(Settings::load(&path), s);

        // Unknown or broken values fall back to defaults instead of failing.
        std::fs::write(&path, "theme = \"purple\"").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
