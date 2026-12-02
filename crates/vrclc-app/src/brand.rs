//! VRC-LC's one icon (packaging/vrc-lc.svg), used everywhere: window, tray, desktop
//! notifications and the VR overlay, plus the desktop-notification helper.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The icon itself, built into the program so every package shows the same one.
pub const SVG: &[u8] = include_bytes!("../../../packaging/vrc-lc.svg");

/// The icon's (and desktop file's) name: the Flatpak app ID inside Flatpak, else "vrc-lc".
pub fn icon_name() -> String {
    std::env::var("FLATPAK_ID").unwrap_or_else(|_| "vrc-lc".into())
}

/// The icon drawn at `size`×`size`, as straight (not premultiplied) RGBA.
pub fn rgba(size: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(SVG, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect())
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

#[cfg(test)]
mod tests {
    #[test]
    fn icon_draws() {
        let px = super::rgba(32).expect("icon renders");
        assert_eq!(px.len(), 32 * 32 * 4);
        // The bubble is white in the middle and transparent in the corner.
        let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(0, 31)[3], 0);
        assert!(at(16, 6).iter().all(|&v| v > 200), "{:?}", at(16, 6));
    }
}
