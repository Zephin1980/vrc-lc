//! A small log file for problems, so they can be looked at after the fact:
//! `$XDG_STATE_HOME/vrc-lc/vrc-lc.log` (usually `~/.local/state/vrc-lc/vrc-lc.log`).
//!
//! Only the app turns it on ([`init`]); tests and examples write nothing. Entries never
//! contain passwords, cookies or tokens.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Start a fresh file once the log passes this size; the previous one is kept as `.1`.
const MAX_BYTES: u64 = 1024 * 1024;

static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("vrc-lc/vrc-lc.log"))
}

/// Turns logging on, writing to `path`.
pub fn init(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    *LOG_PATH.lock().unwrap() = Some(path.to_path_buf());
    write("INFO", &format!("VRC-LC {} started", env!("CARGO_PKG_VERSION")));
}

pub fn warn(message: &str) {
    write("WARN", message);
}

pub fn info(message: &str) {
    write("INFO", message);
}

fn write(level: &str, message: &str) {
    let guard = LOG_PATH.lock().unwrap();
    let Some(path) = guard.as_ref() else { return };
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {level} {message}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}
