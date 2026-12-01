//! Runs the VR overlay program (`vrc-lc-overlay`) while SteamVR is running and keeps it
//! fed with where you are, recent events and pop-ups.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use vrclc_core::overlay_protocol::{OverlayMessage, OverlaySettings};
use vrclc_core::process::steamvr_running;

/// Lines kept to replay when the overlay (re)starts.
const REPLAY_LINES: usize = 8;
/// Wait this long before restarting an overlay that exited on its own.
const RESTART_DELAY: Duration = Duration::from_secs(15);
/// The overlay exits with this when SteamVR is running but can't take overlays yet
/// (still starting, or a wireless headset hasn't connected). Try again sooner, quietly.
const NOT_READY_EXIT: i32 = 3;
const NOT_READY_DELAY: Duration = Duration::from_secs(5);

struct Running {
    child: Child,
    stdin: ChildStdin,
    started: Instant,
}

#[derive(Default)]
struct Manager {
    settings: OverlaySettings,
    running: Option<Running>,
    /// Earliest time to try starting again after a failure.
    retry_at: Option<Instant>,
    last_where: Option<OverlayMessage>,
    /// Oldest first.
    recent: Vec<OverlayMessage>,
    /// Shown in Settings.
    status: String,
    /// The last start found SteamVR not ready yet.
    waiting_for_headset: bool,
}

thread_local! {
    static MANAGER: RefCell<Manager> = RefCell::new(Manager::default());
}

/// The overlay program: next to this one (a build or an install).
fn overlay_program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("vrc-lc-overlay");
    path.is_file().then_some(path)
}

pub fn configure(settings: OverlaySettings) {
    MANAGER.with(|m| {
        let mut m = m.borrow_mut();
        m.settings = settings.clone();
        if !settings.enabled {
            m.stop();
        } else {
            let msg = m.settings_message();
            m.write(&msg);
        }
    });
}

/// Where you are, for the panel's header.
pub fn set_where(world: String, details: String) {
    let msg = OverlayMessage::Where { world, details };
    MANAGER.with(|m| {
        let mut m = m.borrow_mut();
        if m.last_where.as_ref() != Some(&msg) {
            m.write(&msg);
            m.last_where = Some(msg);
        }
    });
}

pub fn feed(time: String, text: String) {
    let msg = OverlayMessage::Feed { time, text };
    MANAGER.with(|m| {
        let mut m = m.borrow_mut();
        m.write(&msg);
        m.recent.push(msg);
        let extra = m.recent.len().saturating_sub(REPLAY_LINES);
        m.recent.drain(..extra);
    });
}

pub fn toast(title: String, body: String) {
    MANAGER.with(|m| m.borrow_mut().write(&OverlayMessage::Toast { title, body }));
}

/// What Settings should say about the overlay.
pub fn status() -> String {
    MANAGER.with(|m| m.borrow().status.clone())
}

/// Called every few seconds: starts or stops the overlay to match SteamVR.
pub fn tick() {
    MANAGER.with(|m| m.borrow_mut().tick());
}

impl Manager {
    fn settings_message(&self) -> OverlayMessage {
        OverlayMessage::Settings { hand: self.settings.hand, toasts: self.settings.toasts, panel: self.settings.panel }
    }

    fn tick(&mut self) {
        // Notice an overlay that exited (SteamVR quit, or it failed).
        if let Some(r) = &mut self.running {
            if let Ok(Some(status)) = r.child.try_wait() {
                self.running = None;
                if status.code() == Some(NOT_READY_EXIT) {
                    self.retry_at = Some(Instant::now() + NOT_READY_DELAY);
                    self.waiting_for_headset = true;
                } else {
                    self.retry_at = Some(Instant::now() + RESTART_DELAY);
                    if !status.success() {
                        vrclc_core::applog::warn(&format!("VR overlay stopped: {status}"));
                    }
                }
            }
        }
        let vr = steamvr_running();
        if !self.settings.enabled {
            self.status = "Off".into();
            return;
        }
        if !vr {
            self.stop();
            self.status = "Waiting for SteamVR".into();
            return;
        }
        if let Some(r) = &self.running {
            // An overlay that lasts a few seconds got through; stop saying we're waiting.
            if r.started.elapsed() >= NOT_READY_DELAY && self.waiting_for_headset {
                self.waiting_for_headset = false;
                vrclc_core::applog::info("VR overlay started (SteamVR is ready now)");
            }
            if !self.waiting_for_headset {
                self.status = "Showing in SteamVR".into();
            }
            return;
        }
        if self.retry_at.is_some_and(|t| Instant::now() < t) {
            if self.waiting_for_headset {
                self.status = "Waiting for SteamVR to be ready (a wireless headset may still be connecting)".into();
            }
            return;
        }
        let Some(program) = overlay_program() else {
            self.status = "The overlay program isn't installed next to VRC-LC (build it with `cargo build --release`)".into();
            return;
        };
        match Command::new(&program).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take().expect("piped stdin");
                // The overlay reports problems on stderr; keep them in the app log.
                if let Some(stderr) = child.stderr.take() {
                    std::thread::spawn(move || {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                            // "Not ready yet" is routine; the status line covers it.
                            if !line.trim().is_empty() && !line.starts_with("waiting: ") {
                                vrclc_core::applog::warn(&format!("VR overlay said: {line}"));
                            }
                        }
                    });
                }
                self.running = Some(Running { child, stdin, started: Instant::now() });
                self.retry_at = None;
                // While SteamVR isn't ready this runs every few seconds; log it once.
                if !self.waiting_for_headset {
                    self.status = "Showing in SteamVR".into();
                    vrclc_core::applog::info("VR overlay started");
                }
                // Bring the new overlay up to date.
                let mut catch_up = vec![self.settings_message()];
                catch_up.extend(self.last_where.clone());
                catch_up.extend(self.recent.clone());
                for msg in catch_up {
                    self.write(&msg);
                }
            }
            Err(e) => {
                self.status = format!("Couldn't start the overlay: {e}");
                vrclc_core::applog::warn(&self.status);
                self.retry_at = Some(Instant::now() + RESTART_DELAY);
            }
        }
    }

    fn write(&mut self, msg: &OverlayMessage) {
        let Some(r) = &mut self.running else { return };
        if r.stdin.write_all(msg.to_line().as_bytes()).and_then(|_| r.stdin.flush()).is_err() {
            // It's gone; tick() notices and restarts it later.
            let _ = r.child.kill();
            self.running = None;
            self.retry_at = Some(Instant::now() + RESTART_DELAY);
        }
    }

    fn stop(&mut self) {
        if let Some(mut r) = self.running.take() {
            // Closing its input tells the overlay to exit; make sure it does.
            drop(r.stdin);
            std::thread::sleep(Duration::from_millis(200));
            if matches!(r.child.try_wait(), Ok(None)) {
                let _ = r.child.kill();
            }
            let _ = r.child.wait();
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.stop();
    }
}
