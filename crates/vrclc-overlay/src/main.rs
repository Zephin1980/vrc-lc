//! `vrc-lc-overlay`: VRC-LC's SteamVR overlay.
//!
//! The desktop app starts this program while SteamVR runs and sends it one JSON message
//! per line on standard input (see `vrclc_core::overlay_protocol`). It shows a panel on
//! your wrist with your world and recent events, and pop-ups in front of you for invites
//! and friend requests. It exits when its input closes or SteamVR quits.
//!
//! `vrc-lc-overlay --render-sample <dir>` draws both with sample data into PNG files,
//! without VR, for checking the layout.

mod render;
mod vr;

use std::io::BufRead;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use render::{PANEL, PanelState, Renderer, TOAST};
use vrclc_core::overlay_protocol::{Hand, OverlayMessage};

slint::include_modules!();

/// How many feed lines the panel shows.
const FEED_LINES: usize = 8;
/// How long a pop-up stays.
const TOAST_TIME: Duration = Duration::from_secs(6);
/// Panel width on the wrist, and pop-up width in front of you, in metres.
const PANEL_WIDTH: f32 = 0.22;
const TOAST_WIDTH: f32 = 0.55;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--render-sample") {
        let dir = std::path::PathBuf::from(args.get(1).map(String::as_str).unwrap_or("."));
        if let Err(e) = render_sample(&dir) {
            eprintln!("render failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = run() {
        if let Some(e) = e.downcast_ref::<NotReady>() {
            // Common while SteamVR starts, e.g. a wireless headset that hasn't connected yet.
            eprintln!("waiting: {}", e.0);
            std::process::exit(NOT_READY_EXIT);
        }
        eprintln!("vrc-lc-overlay: {e}");
        std::process::exit(2);
    }
}

fn render_sample(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let r = Renderer::new()?;
    let state = PanelState {
        world: "Example Cabin".into(),
        details: "Friends+ · Europe · 7 here".into(),
        clock: "21:42".into(),
        feed: vec![
            ("21:30".into(), "Joined Example Cabin".into()),
            ("21:31".into(), "Example Friend joined".into()),
            ("21:35".into(), "Busy Bee is now Join Me".into()),
            ("21:40".into(), "Another Person left".into()),
            ("21:41".into(), "Sleepy came online".into()),
        ],
    };
    render::save_png(&dir.join("overlay-panel.png"), &r.panel(&state), PANEL)?;
    render::save_png(&dir.join("overlay-toast.png"), &r.toast("Example Friend invited you", "to Example Cabin"), TOAST)?;
    Ok(())
}

/// Exit status for "SteamVR can't take overlays yet"; the app tries again shortly.
/// Keep in step with `NOT_READY_EXIT` in the app's overlay_ui.rs.
const NOT_READY_EXIT: i32 = 3;

#[derive(Debug)]
struct NotReady(String);

impl std::fmt::Display for NotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotReady {}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Connecting as an overlay can start SteamVR. Only ever join one that's already running.
    if !vrclc_core::process::steamvr_running() {
        return Err("SteamVR isn't running".into());
    }
    let renderer = Renderer::new()?;
    let vr = vr::Vr::connect().map_err(|e| NotReady(e.to_string()))?;
    let panel = vr.create_overlay("vrc-lc.panel", "VRC-LC")?;
    let toast = vr.create_overlay("vrc-lc.toast", "VRC-LC notifications")?;
    panel.set_width(PANEL_WIDTH)?;
    toast.set_width(TOAST_WIDTH)?;
    // A little below eye level, a metre ahead, facing you.
    toast.attach(0, vr::rotate_x_then_move(0.0, 0.0, -0.2, -1.0))?;

    // Read messages on another thread so the loop never blocks on input.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(msg) = OverlayMessage::from_line(&line) {
                if tx.send(msg).is_err() {
                    break;
                }
            }
        }
    });

    let mut state = PanelState::default();
    let mut hand = Hand::Left;
    let (mut show_panel, mut show_toasts) = (true, true);
    let mut attached_to: Option<u32> = None;
    let mut dirty = true;
    let mut toast_until: Option<Instant> = None;

    loop {
        loop {
            match rx.try_recv() {
                Ok(OverlayMessage::Where { world, details }) => {
                    state.world = world;
                    state.details = details;
                    dirty = true;
                }
                Ok(OverlayMessage::Feed { time, text }) => {
                    state.feed.push((time, text));
                    let extra = state.feed.len().saturating_sub(FEED_LINES);
                    state.feed.drain(..extra);
                    dirty = true;
                }
                Ok(OverlayMessage::Toast { title, body }) => {
                    if show_toasts {
                        let mut pixels = renderer.toast(&title, &body);
                        toast.set_pixels(&mut pixels, TOAST.0, TOAST.1)?;
                        toast.show(true)?;
                        toast_until = Some(Instant::now() + TOAST_TIME);
                    }
                }
                Ok(OverlayMessage::Settings { hand: h, toasts, panel: p }) => {
                    if h != hand {
                        hand = h;
                        attached_to = None;
                    }
                    show_toasts = toasts;
                    show_panel = p;
                    panel.show(show_panel && attached_to.is_some())?;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The app closed our input: it quit or turned the overlay off.
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if vr.quit_requested() {
            return Ok(());
        }

        // Follow the controller; it can turn off and on while you play.
        let device = vr.hand_device(hand == Hand::Left);
        if device != attached_to {
            match device {
                Some(d) => {
                    // Lying along the forearm, tilted toward you, just behind the wrist.
                    panel.attach(d, vr::rotate_x_then_move(-60.0, 0.0, 0.03, 0.12))?;
                    panel.show(show_panel)?;
                }
                None => panel.show(false)?,
            }
            attached_to = device;
        }

        let clock = chrono::Local::now().format("%H:%M").to_string();
        if clock != state.clock {
            state.clock = clock;
            dirty = true;
        }
        if dirty {
            let mut pixels = renderer.panel(&state);
            panel.set_pixels(&mut pixels, PANEL.0, PANEL.1)?;
            dirty = false;
        }
        if toast_until.is_some_and(|t| Instant::now() >= t) {
            toast.show(false)?;
            toast_until = None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
