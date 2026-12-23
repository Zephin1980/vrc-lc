//! Starting VRC-LC when you log in (UI-BAR-05): an XDG autostart entry,
//! `~/.config/autostart/vrc-lc.desktop`, which KDE, GNOME and the other desktops run at
//! login. The file itself is the setting, so turning it off in the desktop's own
//! autostart settings shows here too.

use std::path::{Path, PathBuf};

/// The flag the entry starts VRC-LC with: straight to the tray when it's on.
pub const AT_LOGIN: &str = "--at-login";

fn entry_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("autostart").join("vrc-lc.desktop"))
}

/// Inside Flatpak the sandbox can't write the desktop's autostart folder.
pub fn available() -> bool {
    std::env::var_os("FLATPAK_ID").is_none()
}

/// The program to start: the AppImage itself, not the copy mounted while it runs.
fn program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

/// Whether the entry is there and not switched off (`Hidden=true` is how desktops turn one off).
pub fn enabled() -> bool {
    entry_path().and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|text| is_on(&text))
}

fn is_on(text: &str) -> bool {
    !text.lines().any(|l| matches!(l.trim().replace(' ', "").as_str(), "Hidden=true" | "X-GNOME-Autostart-enabled=false"))
}

/// Turns starting at login on or off.
pub fn set(on: bool) -> Result<(), String> {
    let path = entry_path().ok_or("no home folder")?;
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let program = program().ok_or("couldn't tell where VRC-LC is installed")?;
    write_entry(&path, &program)
}

/// At start: if it's on, point the entry at this copy (an AppImage may have moved or been
/// updated to a new file name).
pub fn refresh() {
    if !available() || !enabled() {
        return;
    }
    if let (Some(path), Some(program)) = (entry_path(), program()) {
        let wanted = entry(&program);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(wanted.as_str()) {
            if let Err(e) = write_entry(&path, &program) {
                vrclc_core::applog::warn(&format!("couldn't update the login entry: {e}"));
            }
        }
    }
}

fn write_entry(path: &Path, program: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, entry(program)).map_err(|e| e.to_string())
}

fn entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=VRC-LC\nComment=VR Chat Linux Companion, started at login\nExec={} {AT_LOGIN}\nIcon=vrc-lc\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        quote(&program.to_string_lossy())
    )
}

/// Quotes a path for an `Exec=` line, as the desktop entry spec asks.
fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    // The desktop entry format also unescapes backslashes once when it reads the value.
    out.replace('\\', "\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_entry_quotes_the_path_and_starts_in_the_tray() {
        let e = entry(Path::new("/home/me/My Apps/VRC-LC.AppImage"));
        assert!(e.contains("Exec=\"/home/me/My Apps/VRC-LC.AppImage\" --at-login\n"), "{e}");
        assert_eq!(quote("/a/$x\"y"), r#""/a/\\$x\\"y""#);
        assert!(is_on(&e));
        assert!(!is_on(&format!("{e}Hidden=true\n")));
    }
}
