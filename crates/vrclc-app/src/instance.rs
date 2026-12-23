//! One VRC-LC at a time (Settings > Running). The first copy listens on a socket in the
//! user's runtime folder; a second copy that finds it asks it to show its window and quits.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use slint::ComponentHandle;

use crate::MainWindow;

/// Whether this copy owns the socket (and should remove it when it quits).
static OWNER: AtomicBool = AtomicBool::new(false);

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("vrc-lc.sock"),
        _ => {
            let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
            std::env::temp_dir().join(format!("vrc-lc-{user}.sock"))
        }
    }
}

/// Whether another VRC-LC is running (it answers on the socket).
pub fn is_running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}

/// Asks a running VRC-LC to show its window. True if one answered.
pub fn wake_running() -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    stream.write_all(b"show\n").is_ok()
}

/// Becomes the copy others wake. Call once the window exists. If another copy already
/// listens (multiple copies allowed), this one doesn't take over.
pub fn listen(ui: &MainWindow) {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            vrclc_core::applog::warn(&format!("couldn't listen on {}: {e}", path.display()));
            return;
        }
    };
    OWNER.store(true, Ordering::SeqCst);
    let weak = ui.as_weak();
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = BufReader::new(stream).read_line(&mut line);
                if line.trim() == "show" {
                    vrclc_core::applog::info("another VRC-LC was started; showing this window instead");
                    let _ = weak.upgrade_in_event_loop(|ui| bring_forward(&ui));
                }
            }
        })
        .ok();
}

/// Shows the window (also from the tray), un-minimizes it and asks for focus. Some
/// desktops only highlight it in the taskbar rather than let it take focus.
pub fn bring_forward(ui: &MainWindow) {
    use slint::winit_030::WinitWindowAccessor;
    let _ = ui.show();
    ui.window().set_minimized(false);
    ui.window().with_winit_window(|w| w.focus_window());
}

/// Removes the socket when this copy quits.
pub fn release() {
    if OWNER.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(socket_path());
    }
}
