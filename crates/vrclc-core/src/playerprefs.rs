//! Backing up and restoring VRChat's in-game settings.
//!
//! VRChat (a Unity game) keeps its settings as "PlayerPrefs" in the Windows registry under
//! `HKCU\Software\VRChat\VRChat`. Under Proton that's a section of the prefix's `user.reg`
//! text file. Values are kept exactly as Wine wrote them, so nothing has to be decoded.
//!
//! Entries whose names are 32 hex digits plus `_h…` are VRChat's scrambled entries
//! (most likely saved sign-in data). They're never copied into a backup and never
//! touched by a restore.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const SECTION: &str = "[Software\\\\VRChat\\\\VRChat]";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsBackup {
    /// Local time, `YYYY-MM-DD HH:MM:SS`.
    pub saved_at: String,
    /// Entry name to its value exactly as in `user.reg` (`dword:…`, `hex:…` with line
    /// continuations).
    pub entries: BTreeMap<String, String>,
}

fn is_private(name: &str) -> bool {
    let Some((head, tail)) = name.split_once("_h") else { return false };
    head.len() == 32 && head.chars().all(|c| c.is_ascii_hexdigit()) && tail.chars().all(|c| c.is_ascii_digit())
}

/// One `"name"=value` entry and the lines it spans.
struct Entry {
    name: String,
    value: String,
    lines: std::ops::Range<usize>,
}

/// The VRChat section's line range (header excluded) and its entries.
fn section(lines: &[&str]) -> Option<(std::ops::Range<usize>, Vec<Entry>)> {
    let start = lines.iter().position(|l| l.starts_with(SECTION))? + 1;
    let end = lines[start..].iter().position(|l| l.starts_with('[')).map(|i| start + i).unwrap_or(lines.len());
    let mut entries = Vec::new();
    let mut i = start;
    while i < end {
        let line = lines[i];
        let first = i;
        // A value continues on the next line while this one ends in a backslash.
        while i < end && lines[i].ends_with('\\') {
            i += 1;
        }
        i += 1;
        let Some(rest) = line.strip_prefix('"') else { continue };
        let Some((name, value_start)) = rest.split_once("\"=") else { continue };
        let mut value = value_start.to_string();
        for cont in &lines[first + 1..i.min(end)] {
            value.push('\n');
            value.push_str(cont);
        }
        entries.push(Entry { name: name.to_string(), value, lines: first..i.min(end) });
    }
    Some((start..end, entries))
}

/// Copies VRChat's settings out of `user.reg` text.
pub fn backup(user_reg: &str, saved_at: &str) -> Option<SettingsBackup> {
    let lines: Vec<&str> = user_reg.lines().collect();
    let (_, entries) = section(&lines)?;
    Some(SettingsBackup {
        saved_at: saved_at.to_string(),
        entries: entries.into_iter().filter(|e| !is_private(&e.name)).map(|e| (e.name, e.value)).collect(),
    })
}

/// `user.reg` text with VRChat's settings set back to `saved`. Entries the backup
/// doesn't have are left as they are, as is everything outside VRChat's section.
pub fn restore(user_reg: &str, saved: &SettingsBackup) -> Option<String> {
    let lines: Vec<&str> = user_reg.lines().collect();
    let (range, entries) = section(&lines)?;
    let mut out: Vec<String> = lines[..range.start].iter().map(|s| s.to_string()).collect();
    let mut written = std::collections::HashSet::new();
    let mut i = range.start;
    let mut by_line: Vec<&Entry> = entries.iter().collect();
    by_line.sort_by_key(|e| e.lines.start);
    let mut next = by_line.into_iter().peekable();
    while i < range.end {
        match next.peek() {
            Some(e) if e.lines.start == i => {
                match saved.entries.get(&e.name).filter(|_| !is_private(&e.name)) {
                    Some(v) => out.push(format!("\"{}\"={v}", e.name)),
                    None => out.extend(lines[e.lines.clone()].iter().map(|s| s.to_string())),
                }
                written.insert(e.name.clone());
                i = e.lines.end;
                next.next();
            }
            _ => {
                out.push(lines[i].to_string());
                i += 1;
            }
        }
    }
    // Settings in the backup that are gone now go back at the end of the section.
    // Wine leaves an empty line between sections; keep it last.
    let blank_at_end = out.last().is_some_and(|l| l.is_empty());
    if blank_at_end {
        out.pop();
    }
    for (name, value) in &saved.entries {
        if !written.contains(name) && !is_private(name) {
            out.push(format!("\"{name}\"={value}"));
        }
    }
    if blank_at_end {
        out.push(String::new());
    }
    out.extend(lines[range.end..].iter().map(|s| s.to_string()));
    let mut text = out.join("\n");
    if user_reg.ends_with('\n') {
        text.push('\n');
    }
    Some(text)
}

/// Where backups are kept: `$XDG_DATA_HOME/vrc-lc/vrchat-settings/`.
pub fn backup_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("vrc-lc/vrchat-settings"))
}

/// Saved backups, newest first.
pub fn list_backups(dir: &Path) -> Vec<(PathBuf, SettingsBackup)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(PathBuf, SettingsBackup)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| Some((p.clone(), serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?)))
        .collect();
    out.sort_by(|a, b| b.1.saved_at.cmp(&a.1.saved_at));
    out
}

/// True if Wine might still have the prefix's registry open (it writes `user.reg` on
/// exit, which would undo a restore).
pub fn wine_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else { return false };
    entries.filter_map(|e| e.ok()).any(|e| {
        std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| matches!(c.trim(), "wineserver" | "wineserver64"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG: &str = "WINE REGISTRY Version 2\n;; All keys relative to \\\\User\n\n\
[Software\\\\Other] 1\n\"Keep\"=dword:00000001\n\n\
[Software\\\\VRChat\\\\VRChat] 1793863954\n#time=1dd6cf7d31b9006\n\
\"AUDIO_MASTER_ENABLED_h1\"=dword:00000001\n\
\"14C4B06B824EC593239362517F538B29_h1518735675\"=hex:4e,70,48,41,\\\n  31,33,00\n\
\"VRC_NAME_h2\"=hex:41,42,\\\n  43,00\n\
\"FIELD_OF_VIEW_h3\"=dword:0000003c\n\n\
[Software\\\\Wine] 2\n\"Version\"=\"win10\"\n";

    #[test]
    fn backs_up_without_private_entries() {
        let b = backup(REG, "2026-11-05 10:00:00").unwrap();
        assert_eq!(b.entries.len(), 3);
        assert_eq!(b.entries["VRC_NAME_h2"], "hex:41,42,\\\n  43,00");
        assert!(!b.entries.keys().any(|k| k.starts_with("14C4")));
    }

    #[test]
    fn restore_changes_only_vrchat_settings() {
        let saved = backup(REG, "t").unwrap();
        // Since the backup: the field of view changed, the name was deleted, the
        // private entry changed.
        let now = REG.replace("dword:0000003c", "dword:0000005a").replace("\"VRC_NAME_h2\"=hex:41,42,\\\n  43,00\n", "").replace("4e,70,48,41", "ff,ff,ff,ff");
        let restored = restore(&now, &saved).unwrap();
        assert!(restored.contains("\"FIELD_OF_VIEW_h3\"=dword:0000003c"));
        assert!(restored.contains("\"VRC_NAME_h2\"=hex:41,42,\\\n  43,00"));
        assert!(restored.contains("ff,ff,ff,ff"), "private entries are left as they are");
        assert!(restored.contains("[Software\\\\Other] 1\n\"Keep\"=dword:00000001"));
        assert!(restored.contains("[Software\\\\Wine] 2\n\"Version\"=\"win10\"\n"));
        assert!(restored.contains("#time=1dd6cf7d31b9006"));
        // The restored name sits inside VRChat's section, before the blank line.
        let sec = restored.split("[Software\\\\VRChat\\\\VRChat]").nth(1).unwrap().split("\n[").next().unwrap();
        assert!(sec.contains("VRC_NAME_h2"));
        // Restoring the same state again changes nothing.
        assert_eq!(restore(&restored, &saved).unwrap(), restored);
    }

    #[test]
    fn restoring_unchanged_settings_is_identity() {
        let saved = backup(REG, "t").unwrap();
        assert_eq!(restore(REG, &saved).unwrap(), REG);
    }

    #[test]
    fn no_vrchat_section() {
        assert_eq!(backup("WINE REGISTRY Version 2\n", "t"), None);
    }
}
