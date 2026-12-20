//! `vrc-lc-overlay`: VRC-LC's SteamVR overlay.
//!
//! The desktop app starts this program while SteamVR runs and sends it one JSON message
//! per line on standard input (see `vrclc_core::overlay_protocol`). It shows a panel on
//! your wrist with your world and recent events, and pop-ups in front of you for
//! notifications. Your other hand presses the panel's buttons (touch it, or point and pull
//! the trigger), and in move mode grabs the panel or a sample pop-up with the grip to place
//! them. Changes made here go back to the app on standard output. It exits when its input
//! closes or SteamVR quits.
//!
//! `vrc-lc-overlay --render-sample <dir>` draws both with sample data into PNG files,
//! without VR, for checking the layout.

mod backend;
mod pose;
mod render;
mod vr;
mod xr;

use std::io::{BufRead, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use backend::{Backend, Buttons, Hit, Surface, VrError};
use pose::Transform;
use render::{PANEL, PanelState, Renderer, TOAST, View};
use vrclc_core::overlay_protocol::{Hand, OverlayEvent, OverlayMessage, OverlaySettings, ToastSpot};
use vrclc_core::settings::NotificationSettings;

slint::include_modules!();

/// How many feed lines the panel shows.
const FEED_LINES: usize = 6;
/// How long a pop-up stays.
const TOAST_TIME: Duration = Duration::from_secs(6);
/// Panel width on the wrist, and pop-up width in front of you, in metres.
const PANEL_WIDTH: f32 = 0.22;
const TOAST_WIDTH: f32 = 0.55;
/// How close (metres) a hand must be to an overlay's surface to grab it.
const GRAB_REACH: f32 = 0.12;
/// Pointing works from this close; touching (closer than POKE) clicks.
const POINT_REACH: f32 = 0.35;
const POKE: f32 = 0.015;
/// The beam shows while you aim at the panel from this close, and is this long until it hits.
const AIM_REACH: f32 = 0.6;
const BEAM_LENGTH: f32 = 0.3;
/// A press uses where you pointed up to this long before it.
const PRESS_LOOKBACK: Duration = Duration::from_millis(90);
/// Presses closer together than this count once.
const PRESS_GAP: Duration = Duration::from_millis(350);
/// The wrist panel's default spot, relative to the left controller: lying along the top of
/// the forearm, tilted toward you, just behind the wrist.
fn default_panel() -> Transform {
    pose::rotate_x_then_move(-60.0, 0.0, 0.03, 0.12)
}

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
        if let Some(e) = e.downcast_ref::<Unsupported>() {
            // Trying again won't help until the runtime changes.
            eprintln!("vrc-lc-overlay: {}", e.0);
            std::process::exit(UNSUPPORTED_EXIT);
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
        ..Default::default()
    };
    render::save_png(&dir.join("overlay-panel.png"), &r.panel(&state), PANEL)?;
    let settings = PanelState {
        view: View::Settings,
        toggles: toggles(&OverlaySettings::default(), &NotificationSettings::default()),
        spot: ToastSpot::Bottom.index(),
        cursor: Some((150.0, 200.0)),
        ..state.clone()
    };
    render::save_png(&dir.join("overlay-settings.png"), &r.panel(&settings), PANEL)?;
    let moving = PanelState { view: View::Move, highlight: true, ..state };
    render::save_png(&dir.join("overlay-move.png"), &r.panel(&moving), PANEL)?;
    render::save_png(&dir.join("overlay-toast.png"), &r.toast("Example Friend invited you", "to Example Cabin", false), TOAST)?;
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

/// The runtime that's running can't show overlays as it's set up (the reason says why).
/// Keep in step with `UNSUPPORTED_EXIT` in the app's overlay_ui.rs.
const UNSUPPORTED_EXIT: i32 = 4;

#[derive(Debug)]
struct Unsupported(String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

/// The VR settings view's switches: outputs first, then the notification types.
fn toggles(o: &OverlaySettings, n: &NotificationSettings) -> Vec<(String, String, bool)> {
    [
        ("vr", "Pop-ups in VR", o.toasts),
        ("desktop", "Desktop notifications", n.enabled),
        ("invites", "Invites", n.invites),
        ("invite_requests", "Requests for an invite", n.invite_requests),
        ("friend_requests", "Friend requests", n.friend_requests),
        ("friendship_changes", "New friends and unfriends", n.friendship_changes),
        ("friend_online", "A friend comes online", n.friend_online),
        ("friend_offline", "A friend goes offline", n.friend_offline),
        ("friend_joined_instance", "A friend joins your instance", n.friend_joined_instance),
        ("friend_left_instance", "A friend leaves your instance", n.friend_left_instance),
    ]
    .into_iter()
    .map(|(k, l, on)| (k.to_string(), l.to_string(), on))
    .collect()
}

/// Flips one switch from the settings view.
fn flip(key: &str, o: &mut OverlaySettings, n: &mut NotificationSettings) {
    let b = match key {
        "vr" => &mut o.toasts,
        "desktop" => &mut n.enabled,
        "invites" => &mut n.invites,
        "invite_requests" => &mut n.invite_requests,
        "friend_requests" => &mut n.friend_requests,
        "friendship_changes" => &mut n.friendship_changes,
        "friend_online" => &mut n.friend_online,
        "friend_offline" => &mut n.friend_offline,
        "friend_joined_instance" => &mut n.friend_joined_instance,
        "friend_left_instance" => &mut n.friend_left_instance,
        _ => return,
    };
    *b = !*b;
}

/// The panel's pose relative to the hand it's on.
fn panel_pose(o: &OverlaySettings) -> Transform {
    let left = o.panel_pose.unwrap_or_else(|| if o.watch { pose::watch_face(30.0, 0.0, 0.035, 0.13) } else { default_panel() });
    if o.hand == Hand::Right { pose::mirror_x(&left) } else { left }
}

/// Where pop-ups go, relative to the headset.
fn toast_pose(o: &OverlaySettings) -> Transform {
    let (x, y, z) = o.toast_spot.offset();
    pose::facing_origin(x, y, z)
}

/// Tells the app something changed here.
fn report(event: OverlayEvent) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(event.to_line().as_bytes());
    let _ = out.flush();
}

/// The input manifest and bindings, written where SteamVR can read them.
fn write_input_files() -> std::io::Result<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .ok_or_else(|| std::io::Error::other("no cache folder"))?;
    let dir = base.join("vrc-lc").join("openvr-input");
    std::fs::create_dir_all(&dir)?;
    for (name, text) in [
        ("actions.json", include_str!("../input/actions.json")),
        ("bindings_knuckles.json", include_str!("../input/bindings_knuckles.json")),
        ("bindings_oculus_touch.json", include_str!("../input/bindings_oculus_touch.json")),
        ("bindings_vive_controller.json", include_str!("../input/bindings_vive_controller.json")),
        ("bindings_hpmotioncontroller.json", include_str!("../input/bindings_hpmotioncontroller.json")),
    ] {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(dir.join("actions.json"))
}

/// The beam's picture: a thin bright core with soft blue edges, fading out toward its far end.
/// 512x6, so it's about len/85 thick.
fn beam_pixels() -> (Vec<u8>, (u32, u32)) {
    let (w, h) = (512u32, 6u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let edge = (y as f32 + 0.5 - h as f32 / 2.0).abs() / (h as f32 / 2.0);
        for x in 0..w {
            let along = x as f32 / (w - 1) as f32;
            let fade = (1.0 - along * 0.6).clamp(0.0, 1.0);
            let core = 1.0 - edge;
            let a = (core.powf(0.6) * fade * 255.0) as u8;
            let white = (core * 255.0) as u8;
            px.extend_from_slice(&[white.max(110), white.max(170), 255, a]);
        }
    }
    (px, (w, h))
}

/// The dot where the beam lands: white with a blue ring.
fn dot_pixels() -> (Vec<u8>, (u32, u32)) {
    let n = 32u32;
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    let c = (n as f32 - 1.0) / 2.0;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt() / c;
            let (rgb, a) = if d <= 0.62 { ([255, 255, 255], 255) } else if d <= 1.0 { ([106, 160, 255], 255) } else { ([0, 0, 0], 0) };
            px.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    (px, (n, n))
}

/// The panel held in move mode: by which hand, and its pose relative to that controller.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    hand: usize,
    offset: Transform,
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Connecting can start SteamVR. Only ever join a runtime that's already running.
    if vrclc_core::process::steamvr_running() {
        let renderer = Renderer::new()?;
        let mut vr = vr::Vr::connect().map_err(|e| NotReady(e.to_string()))?;
        // Buttons and grabbing need SteamVR Input; without it the overlay still shows.
        if let Err(e) = write_input_files().map_err(|e| e.to_string()).and_then(|p| vr.setup_input(&p).map_err(|e| e.to_string())) {
            eprintln!("controller input unavailable, the panel can't be touched or moved: {e}");
        }
        run_on(&vr, &renderer)
    } else if vrclc_core::process::openxr_runtime_running() {
        let renderer = Renderer::new()?;
        let xr = xr::Xr::connect().map_err(|e| -> Box<dyn std::error::Error> {
            match e {
                xr::ConnectError::NotReady(e) => Box::new(NotReady(e)),
                xr::ConnectError::Unsupported(e) => Box::new(Unsupported(e)),
            }
        })?;
        run_on(&xr, &renderer)
    } else {
        Err("no VR runtime is running".into())
    }
}

fn run_on<B: Backend>(vr: &B, renderer: &Renderer) -> Result<(), Box<dyn std::error::Error>> {
    let panel = vr.create_overlay("vrc-lc.panel", "VRC-LC")?;
    let toast = vr.create_overlay("vrc-lc.toast", "VRC-LC notifications")?;
    panel.set_width(PANEL_WIDTH)?;
    toast.set_width(TOAST_WIDTH)?;
    // Above other apps' overlays (and so above anything else on your wrist).
    let _ = panel.set_sort_order(100);
    let _ = toast.set_sort_order(100);
    // The pointing beam (under the panel, so the part past it is hidden) and the dot
    // where it lands (over the panel).
    let beam = vr.create_overlay("vrc-lc.beam", "VRC-LC pointer")?;
    let dot = vr.create_overlay("vrc-lc.dot", "VRC-LC pointer dot")?;
    let _ = beam.set_sort_order(99);
    let _ = dot.set_sort_order(101);
    let (mut beam_px, beam_size) = beam_pixels();
    beam.set_pixels(&mut beam_px, beam_size.0, beam_size.1)?;
    let (mut dot_px, dot_size) = dot_pixels();
    dot.set_pixels(&mut dot_px, dot_size.0, dot_size.1)?;
    dot.set_width(0.012)?;
    let (mut beam_shown, mut dot_shown) = (false, false);
    let panel_height = PANEL_WIDTH * PANEL.1 as f32 / PANEL.0 as f32;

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
    let mut overlay = OverlaySettings::default();
    let mut notes = NotificationSettings::default();
    let mut attached_to: Option<u32> = None;
    let mut panel_rel = panel_pose(&overlay);
    let mut toast_rel = toast_pose(&overlay);
    toast.attach(0, toast_rel)?;
    let mut dirty = true;
    let mut toast_until: Option<Instant> = None;
    let mut last_buttons = [Buttons::default(); 2];
    let mut held: Option<Held> = None;
    // Touching the panel last frame (a touch clicks once, when it starts).
    let mut was_touching = false;

    // Placement mode: the panel is highlighted and can be grabbed.
    let set_move_mode = |on: bool, state: &mut PanelState, _toast_until: &mut Option<Instant>| -> Result<(), VrError> {
        state.view = if on { View::Move } else { View::Home };
        state.highlight = on;
        Ok(())
    };
    // Picking a spot shows a sample pop-up there for a moment.
    let preview_toast = |toast_until: &mut Option<Instant>| -> Result<(), VrError> {
        let mut px = renderer.toast("Pop-ups appear here", "", false);
        toast.set_pixels(&mut px, TOAST.0, TOAST.1)?;
        toast.show(true)?;
        *toast_until = Some(Instant::now() + Duration::from_secs(3));
        Ok(())
    };
    // Presses: when the last one was (to ignore bounces and touch + trigger together), and
    // where you pointed lately (pulling a trigger tips the controller, so a press uses where
    // you were pointing a moment before).
    let mut last_press = Instant::now() - Duration::from_secs(1);
    let mut recent_aim: std::collections::VecDeque<(Instant, (f32, f32))> = Default::default();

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
                    if overlay.toasts && state.view != View::Move {
                        let mut pixels = renderer.toast(&title, &body, false);
                        toast.set_pixels(&mut pixels, TOAST.0, TOAST.1)?;
                        toast.show(true)?;
                        toast_until = Some(Instant::now() + TOAST_TIME);
                    }
                }
                Ok(OverlayMessage::Settings { overlay: o, notifications: n }) => {
                    if o.hand != overlay.hand {
                        attached_to = None;
                    }
                    overlay = o;
                    notes = n;
                    if held.is_none() {
                        panel_rel = panel_pose(&overlay);
                        toast_rel = toast_pose(&overlay);
                        toast.attach(0, toast_rel)?;
                        if let Some(d) = attached_to {
                            panel.attach(d, panel_rel)?;
                        }
                    }
                    panel.show(overlay.panel && attached_to.is_some() || state.view == View::Move)?;
                    dirty = true;
                }
                Ok(OverlayMessage::Adjust { on }) => {
                    set_move_mode(on, &mut state, &mut toast_until)?;
                    if on {
                        panel.show(attached_to.is_some())?;
                    }
                    dirty = true;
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
        let wrist_left = overlay.hand == Hand::Left;
        let device = vr.hand_device(wrist_left);
        if device != attached_to {
            match device {
                Some(d) => {
                    panel.attach(d, panel_rel)?;
                    panel.show(overlay.panel || state.view == View::Move)?;
                }
                None => panel.show(false)?,
            }
            attached_to = device;
        }

        // Your hands: the other one touches and points; in move mode either grabs.
        let panel_visible = attached_to.is_some() && (overlay.panel || state.view == View::Move);
        let mut busy = false;
        if vr.has_input() && (panel_visible || held.is_some()) {
            let poses = vr.poses();
            let buttons = vr.buttons();
            let hand_pose = |i: usize| vr.hand_device(i == 0).and_then(|d| poses.get(d as usize).copied().flatten());
            // Pointing uses the hand's aim pose; the raw device pose points off at an angle.
            let aim_pose = |i: usize| vr.aim_pose(i).or_else(|| hand_pose(i));
            let wrist = attached_to.and_then(|d| poses.get(d as usize).copied().flatten());
            let head = poses.first().copied().flatten();
            let other = if wrist_left { 1 } else { 0 };

            // Pointing at / touching the panel with the other hand. The beam and dot are
            // overlays of their own, so pointing never redraws the panel.
            let mut aim: Option<(Transform, Option<Hit>)> = None;
            if held.is_none() {
                if let (Some(c), Some(w)) = (aim_pose(other), wrist) {
                    let (from, dir) = (pose::position(&c), pose::forward(&c));
                    let hit = panel.hit(from, dir).filter(|h| h.distance <= POINT_REACH);
                    // Show the beam when aiming roughly at the panel from nearby, before it hits.
                    let centre = pose::position(&pose::mul(&w, &panel_rel));
                    let to = [centre[0] - from[0], centre[1] - from[1], centre[2] - from[2]];
                    let dist = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
                    let facing = dist > 1e-4 && (to[0] * dir[0] + to[1] * dir[1] + to[2] * dir[2]) / dist > 0.75;
                    if hit.is_some() || (facing && dist <= AIM_REACH) {
                        aim = Some((c, hit));
                    }
                    let now = Instant::now();
                    if let Some(h) = hit {
                        recent_aim.push_back((now, (h.u * PANEL.0 as f32, h.v * PANEL.1 as f32)));
                    }
                    while recent_aim.front().is_some_and(|(t, _)| now.duration_since(*t) > PRESS_LOOKBACK) {
                        recent_aim.pop_front();
                    }
                    let pulled = buttons[other].press && !last_buttons[other].press;
                    let touching = hit.is_some_and(|h| h.distance <= POKE);
                    let poked = touching && !was_touching;
                    was_touching = touching;
                    // The oldest spot within the look-back: where you aimed before the pull.
                    let at = recent_aim.front().map(|(_, at)| *at);
                    if let (true, Some(at)) = (pulled || poked, at) {
                        if now.duration_since(last_press) >= PRESS_GAP {
                            last_press = now;
                            vr.buzz(other);
                            for a in renderer.click(&state, at.0, at.1) {
                                handle_action(&a, &mut state, &mut overlay, &mut notes, &mut toast_until, &set_move_mode)?;
                                if a.starts_with("spot:") {
                                    toast_rel = toast_pose(&overlay);
                                    toast.attach(0, toast_rel)?;
                                    preview_toast(&mut toast_until)?;
                                }
                            }
                            panel.show(overlay.panel || state.view == View::Move)?;
                            dirty = true;
                        }
                    }
                }
            }
            match (aim, head) {
                (Some((c, hit)), Some(hd)) => {
                    let len = hit.map(|h| h.distance).unwrap_or(BEAM_LENGTH).max(0.01);
                    beam.set_width(len)?;
                    beam.place(pose::beam(pose::position(&c), pose::forward(&c), len, pose::position(&hd)))?;
                    beam.set_alpha(if hit.is_some() { 1.0 } else { 0.45 })?;
                    match (hit, wrist) {
                        (Some(h), Some(w)) => {
                            let lift = 0.002;
                            let at = [h.point[0] + h.normal[0] * lift, h.point[1] + h.normal[1] * lift, h.point[2] + h.normal[2] * lift];
                            dot.place(pose::moved_to(&pose::mul(&w, &panel_rel), at))?;
                            if !dot_shown {
                                dot.show(true)?;
                                dot_shown = true;
                            }
                        }
                        _ => {
                            if dot_shown {
                                dot.show(false)?;
                                dot_shown = false;
                            }
                        }
                    }
                    if !beam_shown {
                        beam.show(true)?;
                        beam_shown = true;
                    }
                    busy = true;
                }
                _ => {
                    if beam_shown {
                        beam.show(false)?;
                        beam_shown = false;
                    }
                    if dot_shown {
                        dot.show(false)?;
                        dot_shown = false;
                    }
                }
            }

            // Grabbing in move mode.
            if state.view == View::Move {
                if held.is_none() {
                    for h in 0..2 {
                        if !(buttons[h].grab && !last_buttons[h].grab) {
                            continue;
                        }
                        let Some(c) = hand_pose(h) else { continue };
                        let p = pose::position(&c);
                        let near = |abs: &Transform, height: f32, width: f32| {
                            let l = pose::to_local(abs, p);
                            l[0].abs() <= width / 2.0 + GRAB_REACH && l[1].abs() <= height / 2.0 + GRAB_REACH && l[2].abs() <= GRAB_REACH
                        };
                        // The panel can't be grabbed by the hand it sits on.
                        if h == other {
                            if let Some(w) = wrist {
                                let abs = pose::mul(&w, &panel_rel);
                                if near(&abs, panel_height, PANEL_WIDTH) {
                                    held = Some(Held { hand: h, offset: pose::mul(&pose::inverse(&c), &abs) });
                                }
                            }
                        }
                        if held.is_some() {
                            vr.buzz(h);
                            break;
                        }
                    }
                }
                if let Some(Held { hand, offset }) = held {
                    if let (Some(c), Some(w), Some(d)) = (hand_pose(hand), wrist, attached_to) {
                        panel_rel = pose::mul(&pose::inverse(&w), &pose::mul(&c, &offset));
                        panel.attach(d, panel_rel)?;
                    }
                    if !buttons[hand].grab {
                        // Let go: keep it there.
                        overlay.panel_pose = Some(if wrist_left { panel_rel } else { pose::mirror_x(&panel_rel) });
                        held = None;
                        vr.buzz(hand);
                        report(OverlayEvent::Changed { overlay: overlay.clone(), notifications: notes.clone() });
                        dirty = true;
                    }
                }
                busy = true;
            }
            last_buttons = buttons;
        }

        let clock = chrono::Local::now().format("%H:%M").to_string();
        if clock != state.clock {
            state.clock = clock;
            dirty = true;
        }
        if dirty {
            state.toggles = toggles(&overlay, &notes);
            state.spot = overlay.toast_spot.index();
            let mut pixels = renderer.panel(&state);
            panel.set_pixels(&mut pixels, PANEL.0, PANEL.1)?;
            dirty = false;
        }
        if toast_until.is_some_and(|t| Instant::now() >= t) {
            toast.show(false)?;
            toast_until = None;
        }
        // Smooth while you're pointing or moving things; relaxed otherwise.
        vr.pace(busy)?;
    }
}

/// Does what a panel button asks.
fn handle_action(
    action: &str,
    state: &mut PanelState,
    overlay: &mut OverlaySettings,
    notes: &mut NotificationSettings,
    toast_until: &mut Option<Instant>,
    set_move_mode: &impl Fn(bool, &mut PanelState, &mut Option<Instant>) -> Result<(), VrError>,
) -> Result<(), VrError> {
    match action {
        "move" => {
            set_move_mode(true, state, toast_until)?;
            report(OverlayEvent::Adjusting { on: true });
        }
        "done" => {
            set_move_mode(false, state, toast_until)?;
            report(OverlayEvent::Adjusting { on: false });
        }
        "settings" => state.view = View::Settings,
        "back" => state.view = View::Home,
        a => {
            if let Some(key) = a.strip_prefix("toggle:") {
                flip(key, overlay, notes);
            } else if let Some(i) = a.strip_prefix("spot:").and_then(|i| i.parse::<usize>().ok()) {
                overlay.toast_spot = ToastSpot::from_index(i);
            } else {
                return Ok(());
            }
            report(OverlayEvent::Changed { overlay: overlay.clone(), notifications: notes.clone() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_flip_the_right_setting() {
        let (mut o, mut n) = (OverlaySettings::default(), NotificationSettings::default());
        for (key, _, on) in toggles(&o, &n) {
            flip(&key, &mut o, &mut n);
            let now = toggles(&o, &n).into_iter().find(|(k, _, _)| *k == key).unwrap().2;
            assert_eq!(now, !on, "{key}");
        }
    }

    #[test]
    fn panel_pose_mirrors_for_the_right_hand() {
        let left = OverlaySettings::default();
        let right = OverlaySettings { hand: Hand::Right, ..Default::default() };
        assert_eq!(panel_pose(&left), default_panel());
        assert_eq!(panel_pose(&right), pose::mirror_x(&default_panel()));
    }

    #[test]
    fn toast_spots() {
        let bottom = toast_pose(&OverlaySettings::default());
        assert!((bottom[1][3] + 0.25).abs() < 1e-6);
    }

    #[test]
    fn clicks_reach_buttons() {
        let r = Renderer::new().unwrap();
        let home = PanelState::default();
        // The Move and Settings buttons sit along the bottom of the panel.
        assert_eq!(r.click(&home, PANEL.0 as f32 * 0.25, PANEL.1 as f32 - 50.0), vec!["move".to_string()]);
        assert_eq!(r.click(&home, PANEL.0 as f32 * 0.75, PANEL.1 as f32 - 50.0), vec!["settings".to_string()]);
        let settings = PanelState { view: View::Settings, toggles: toggles(&OverlaySettings::default(), &NotificationSettings::default()), ..Default::default() };
        let hits = r.click(&settings, 100.0, 80.0);
        assert!(hits.iter().any(|h| h.starts_with("toggle:")), "{hits:?}");
    }
}
