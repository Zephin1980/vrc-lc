//! The app's side of VRC-LC's icon (see `vrclc_core::brand`): its name for the desktop and
//! the desktop-notification helper.

use std::path::PathBuf;
use std::sync::OnceLock;

pub use vrclc_core::brand::{SVG, rgba};

/// The icon's (and desktop file's) name: the Flatpak app ID inside Flatpak, else "vrc-lc".
pub fn icon_name() -> String {
    std::env::var("FLATPAK_ID").unwrap_or_else(|_| "vrc-lc".into())
}

/// What to give the notification server as the icon. Outside Flatpak, a copy of the SVG
/// in the cache folder, so it works even when the icon isn't installed (AppImage); inside
/// Flatpak, the exported icon's name (the sandbox's files aren't visible to the desktop).
fn notification_icon() -> &'static str {
    static ICON: OnceLock<String> = OnceLock::new();
    ICON.get_or_init(|| {
        if std::env::var_os("FLATPAK_ID").is_some() {
            return icon_name();
        }
        let dir = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .map(|d| d.join("vrc-lc"));
        if let Some(dir) = dir {
            let path = dir.join("vrc-lc.svg");
            if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, SVG).is_ok() {
                return path.to_string_lossy().into_owned();
            }
        }
        icon_name()
    })
}

/// Shows a desktop notification with VRC-LC's icon. Talking to D-Bus can block briefly,
/// so it happens on its own thread.
pub fn notify(title: String, body: String) {
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("VRC-LC")
            .summary(&title)
            .body(&body)
            .icon(notification_icon())
            .hint(notify_rust::Hint::DesktopEntry(icon_name()))
            .show();
    });
}
