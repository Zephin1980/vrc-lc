//! Runs the VR overlay program (`vrc-lc-overlay`) while SteamVR (or an OpenXR runtime such
//! as Monado or WiVRn) is running and keeps it
//! fed with where you are, recent events and pop-ups. Changes made in VR (moving things,
//! its settings view) come back on the overlay's output and go to `on_event`'s handler.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use vrclc_core::overlay_protocol::{OverlayEvent, OverlayMessage, OverlaySettings};
use vrclc_core::settings::NotificationSettings;
use vrclc_core::process::{openxr_runtime_running, steamvr_running};

/// The VR runtime that's running, by name: SteamVR first (the overlay uses it when both are).
fn vr_runtime() -> Option<&'static str> {
    if steamvr_running() {
        Some("SteamVR")
    } else if openxr_runtime_running() {
        Some("OpenXR")
    } else {
        None
    }
}

/// Lines kept to replay when the overlay (re)starts.
const REPLAY_LINES: usize = 8;
/// Wait this long before restarting an overlay that exited on its own.
const RESTART_DELAY: Duration = Duration::from_secs(15);
/// The overlay exits with this when SteamVR is running but can't take overlays yet
/// (still starting, or a wireless headset hasn't connected). Try again sooner, quietly.
const NOT_READY_EXIT: i32 = 3;
const NOT_READY_DELAY: Duration = Duration::from_secs(5);
/// The overlay exits with this when the running runtime can't show overlays as it's set up
/// (it says why on stderr). Not tried again until the runtime stops and starts.
const UNSUPPORTED_EXIT: i32 = 4;

struct Running {
    child: Child,
    stdin: ChildStdin,
    started: Instant,
}

#[derive(Default)]
struct Manager {
    settings: OverlaySettings,
    notifications: NotificationSettings,
    /// Placement mode is on (re-sent if the overlay restarts).
    adjusting: bool,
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
    /// The running runtime can't take the overlay: why (until the runtime stops).
    unsupported: Option<String>,
    /// The overlay's last complaint on stderr, shared with the thread that reads it.
    last_error: std::sync::Arc<std::sync::Mutex<String>>,
}

thread_local! {
    static MANAGER: RefCell<Manager> = RefCell::new(Manager::default());
    static ON_EVENT: RefCell<Option<Box<dyn Fn(OverlayEvent)>>> = RefCell::new(None);
}

/// What to do with changes made in VR (runs on the UI thread).
pub fn on_event(f: impl Fn(OverlayEvent) + 'static) {
    ON_EVENT.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

fn deliver(event: OverlayEvent) {
    if let OverlayEvent::Adjusting { on } = event {
        MANAGER.with(|m| m.borrow_mut().adjusting = on);
    }
    // Take the handler out while it runs, so it can call back into this module.
    let handler = ON_EVENT.with(|h| h.borrow_mut().take());
    if let Some(f) = handler {
        f(event);
        ON_EVENT.with(|h| {
            let mut slot = h.borrow_mut();
            if slot.is_none() {
                *slot = Some(f);
            }
        });
    }
}

/// Starts or stops placement mode in VR.
pub fn adjust(on: bool) {
    MANAGER.with(|m| {
        let mut m = m.borrow_mut();
        m.adjusting = on;
        m.write(&OverlayMessage::Adjust { on });
    });
}

/// The overlay program: next to this one (a build or an install).
fn overlay_program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("vrc-lc-overlay");
    path.is_file().then_some(path)
}

pub fn configure(settings: OverlaySettings, notifications: NotificationSettings) {
    MANAGER.with(|m| {
        let mut m = m.borrow_mut();
        m.settings = settings.clone();
        m.notifications = notifications;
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
        OverlayMessage::Settings { overlay: self.settings.clone(), notifications: self.notifications.clone() }
    }

    fn tick(&mut self) {
        // Notice an overlay that exited (SteamVR quit, or it failed).
        if let Some(r) = &mut self.running {
            if let Ok(Some(status)) = r.child.try_wait() {
                self.running = None;
                if status.code() == Some(UNSUPPORTED_EXIT) {
                    let why = self.last_error.lock().unwrap().clone();
                    vrclc_core::applog::warn(&format!("VR overlay can't run here: {why}"));
                    self.unsupported = Some(why);
                } else if status.code() == Some(NOT_READY_EXIT) {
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
        let vr = vr_runtime();
        if !self.settings.enabled {
            self.status = "Off".into();
            return;
        }
        let Some(runtime) = vr else {
            self.unsupported = None;
            self.stop();
            self.status = "Waiting for SteamVR, Monado or WiVRn".into();
            return;
        };
        if let Some(why) = &self.unsupported {
            self.status = format!("Can't show in {runtime}: {why}");
            return;
        }
        if let Some(r) = &self.running {
            // An overlay that lasts a few seconds got through; stop saying we're waiting.
            if r.started.elapsed() >= NOT_READY_DELAY && self.waiting_for_headset {
                self.waiting_for_headset = false;
                vrclc_core::applog::info(&format!("VR overlay started ({runtime} is ready now)"));
            }
            if !self.waiting_for_headset {
                self.status = format!("Showing in {runtime}");
            }
            return;
        }
        if self.retry_at.is_some_and(|t| Instant::now() < t) {
            if self.waiting_for_headset {
                self.status = format!("Waiting for {runtime} to be ready (a wireless headset may still be connecting)");
            }
            return;
        }
        let Some(program) = overlay_program() else {
            self.status = "The overlay program isn't installed next to VRC-LC (build it with `cargo build --release`)".into();
            return;
        };
        match Command::new(&program).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(mut child) => {
                let stdin = child.stdin.take().expect("piped stdin");
                // Changes made in VR.
                if let Some(stdout) = child.stdout.take() {
                    std::thread::spawn(move || {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                            if let Some(event) = OverlayEvent::from_line(&line) {
                                let _ = slint::invoke_from_event_loop(move || deliver(event));
                            }
                        }
                    });
                }
                // The overlay reports problems on stderr; keep them in the app log.
                if let Some(stderr) = child.stderr.take() {
                    let last_error = self.last_error.clone();
                    std::thread::spawn(move || {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                            if let Some(note) = line.strip_prefix("info: ") {
                                vrclc_core::applog::info(&format!("VR overlay: {note}"));
                            } else if line.starts_with("libEGL warning") {
                                // Mesa trying drivers that aren't there on NVIDIA systems; harmless.
                                vrclc_core::applog::info(&format!("VR overlay: {line}"));
                            } else if let Some(why) = line.strip_prefix("vrc-lc-overlay: ") {
                                *last_error.lock().unwrap() = why.to_string();
                                vrclc_core::applog::warn(&format!("VR overlay said: {line}"));
                            } else if !line.trim().is_empty() && !line.starts_with("waiting: ") {
                                // "Not ready yet" is routine; the status line covers it.
                                vrclc_core::applog::warn(&format!("VR overlay said: {line}"));
                            }
                        }
                    });
                }
                self.running = Some(Running { child, stdin, started: Instant::now() });
                self.retry_at = None;
                // While SteamVR isn't ready this runs every few seconds; log it once.
                if !self.waiting_for_headset {
                    self.status = format!("Showing in {runtime}");
                    vrclc_core::applog::info(&format!("VR overlay started ({runtime})"));
                }
                // Bring the new overlay up to date.
                let mut catch_up = vec![self.settings_message()];
                if self.adjusting {
                    catch_up.push(OverlayMessage::Adjust { on: true });
                }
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
