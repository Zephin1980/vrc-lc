//! The window's frame: page and menu state, zoom (UI-SHELL-03/04) and the status bar
//! (UI-BAR). Lights are rebuilt once a second from what the rest of the app knows.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, Utc};
use slint::{ComponentHandle, ModelRc, VecModel};
use vrclc_core::Settings;
use vrclc_core::account::Health;
use vrclc_core::settings::zoom_step;

use crate::{MainWindow, StatusLight};

/// What the status bar needs from the game side (filled in by main.rs each second).
#[derive(Default, Clone)]
pub struct GameState {
    pub running_since: Option<Instant>,
    /// The log being read and when its newest event happened.
    pub log_file: Option<String>,
    pub last_event: Option<NaiveDateTime>,
    pub video: Option<String>,
}

struct Shell {
    settings: Arc<Mutex<Settings>>,
    /// The scale factor the desktop gave the window; zoom multiplies it. Read once the
    /// window is on screen.
    base_scale: Option<f32>,
    started: Instant,
    health: Health,
    /// (when, live events so far), one sample a second, for the activity graph.
    samples: VecDeque<(Instant, u64)>,
    game: GameState,
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|s| s.borrow_mut().as_mut().map(f))
}

pub(crate) fn save(settings: &Settings) {
    if let Some(path) = Settings::default_path() {
        if let Err(e) = settings.save(&path) {
            vrclc_core::applog::warn(&format!("couldn't save settings: {e}"));
        }
    }
}

pub fn start(ui: &MainWindow, settings: Arc<Mutex<Settings>>) {
    let w = settings.lock().unwrap().window.clone();
    SHELL.with(|s| {
        *s.borrow_mut() = Some(Shell {
            settings: settings.clone(),
            base_scale: None,
            started: Instant::now(),
            health: Health::default(),
            samples: VecDeque::new(),
            game: GameState::default(),
        })
    });
    ui.set_page(w.page.clone().into());
    ui.set_menu_collapsed(w.menu_collapsed);
    ui.set_menu_favorites_open(w.favorites_open);
    ui.set_menu_social_open(w.social_open);
    ui.set_menu_settings_open(w.settings_open);
    ui.set_clock_zone(w.clock_zone.clone().into());
    ui.on_zone_search({
        let weak = ui.as_weak();
        move |q| {
            if let Some(ui) = weak.upgrade() {
                let found: Vec<slint::SharedString> = zones_matching(&q).into_iter().map(Into::into).collect();
                ui.set_zone_choices(ModelRc::new(VecModel::from(found)));
            }
        }
    });
    ui.on_zone_picked({
        let settings = settings.clone();
        let weak = ui.as_weak();
        move |zone| {
            let Some(ui) = weak.upgrade() else { return };
            {
                let mut st = settings.lock().unwrap();
                st.window.clock_zone = zone.to_string();
                save(&st);
            }
            ui.set_clock_zone(zone);
            tick_clocks(&ui);
        }
    });
    ui.set_panel_tab(w.panel_tab);
    ui.global::<crate::Pages>().set_game_table(w.gamelog_table);
    ui.global::<crate::Details>().set_dock(w.details_dock);
    apply_look(ui, &settings.lock().unwrap().look);
    ui.on_accent_changed({
        let settings = settings.clone();
        let weak = ui.as_weak();
        move |hex| {
            let Some(ui) = weak.upgrade() else { return };
            let hex = hex.trim().to_string();
            if !hex.is_empty() && vrclc_core::settings::parse_hex_color(&hex).is_none() {
                ui.set_accent_hex(settings.lock().unwrap().look.accent.clone().into());
                return;
            }
            let look = {
                let mut s = settings.lock().unwrap();
                s.look.accent = if hex.is_empty() { String::new() } else { format!("#{}", hex.trim_start_matches('#').to_lowercase()) };
                save(&s);
                s.look.clone()
            };
            apply_look(&ui, &look);
        }
    });
    ui.on_look_changed({
        let settings = settings.clone();
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let t = ui.global::<crate::UiTheme>();
            let mut s = settings.lock().unwrap();
            s.look.background = t.get_background_style();
            s.look.corners = t.get_corner_style();
            save(&s);
        }
    });
    ui.on_details_dock_changed({
        let settings = settings.clone();
        move |d| {
            let mut s = settings.lock().unwrap();
            s.window.details_dock = d;
            save(&s);
        }
    });
    // The desktop's scale is known once the window is shown.
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(300), move || {
        if let Some(ui) = weak.upgrade() {
            apply_zoom(&ui, w.zoom);
        }
    });

    ui.on_page_changed({
        let settings = settings.clone();
        let weak = ui.as_weak();
        move |page| {
            if let Some(ui) = weak.upgrade() {
                clear_new(&ui, &page);
                crate::pages_ui::opened(&ui, &page);
            }
            let mut s = settings.lock().unwrap();
            s.window.page = page.to_string();
            if let Some(ui) = weak.upgrade() {
                s.window.favorites_open = ui.get_menu_favorites_open();
                s.window.social_open = ui.get_menu_social_open();
                s.window.settings_open = ui.get_menu_settings_open();
                s.window.panel_tab = ui.get_panel_tab();
            }
            save(&s);
        }
    });
    ui.on_menu_collapsed_changed({
        let settings = settings.clone();
        move |c| {
            let mut s = settings.lock().unwrap();
            s.window.menu_collapsed = c;
            save(&s);
        }
    });
    ui.on_zoom_step({
        let settings = settings.clone();
        let weak = ui.as_weak();
        move |dir| {
            let zoom = {
                let mut s = settings.lock().unwrap();
                s.window.zoom = zoom_step(s.window.zoom, dir);
                save(&s);
                s.window.zoom
            };
            if let Some(ui) = weak.upgrade() {
                apply_zoom(&ui, zoom);
            }
        }
    });
}

thread_local! {
    static NEW_PAGES: std::cell::RefCell<std::collections::HashSet<&'static str>> = Default::default();
}

/// Puts a dot on a page's menu entry: something new arrived while you were elsewhere.
pub fn mark_new(ui: &MainWindow, page: &'static str) {
    if ui.get_page() == page {
        return;
    }
    if NEW_PAGES.with(|n| n.borrow_mut().insert(page)) {
        show_new(ui);
    }
}

fn clear_new(ui: &MainWindow, page: &str) {
    if NEW_PAGES.with(|n| n.borrow_mut().remove(page)) {
        show_new(ui);
    }
}

fn show_new(ui: &MainWindow) {
    let has = |p: &str| NEW_PAGES.with(|n| n.borrow().contains(p));
    ui.set_new_pages(crate::NewPages {
        feed: has("feed"),
        gamelog: has("gamelog"),
        social_log: has("social-log"),
        notifications: has("notifications"),
        screenshots: has("screenshots"),
    });
}

/// Applies the accent colour, background and corners (theme customization).
pub fn apply_look(ui: &MainWindow, look: &vrclc_core::settings::LookSettings) {
    let t = ui.global::<crate::UiTheme>();
    let color = vrclc_core::settings::parse_hex_color(&look.accent)
        .map(|(r, g, b)| slint::Color::from_rgb_u8(r, g, b))
        .unwrap_or(slint::Color::from_argb_u8(0, 0, 0, 0));
    t.set_accent_choice(color);
    t.set_background_style(look.background);
    t.set_corner_style(look.corners);
    ui.set_accent_hex(look.accent.clone().into());
}

/// Scales the whole interface by changing the window's scale factor.
pub fn apply_zoom(ui: &MainWindow, zoom: f32) {
    let base = with(|s| *s.base_scale.get_or_insert_with(|| ui.window().scale_factor())).unwrap_or(1.0);
    ui.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: base * zoom });
    ui.set_zoom_text(format!("Zoom {:.0}%", zoom * 100.0).into());
}

pub fn set_health(h: Health) {
    with(|s| s.health = h);
}

pub fn set_game(g: GameState) {
    with(|s| s.game = g);
}

fn light(label: impl Into<String>, state: i32, tooltip: impl Into<String>) -> StatusLight {
    StatusLight { label: label.into().into(), state, tooltip: tooltip.into().into(), graph: ModelRc::default(), extra: Default::default() }
}

/// "3m", "2h 05m".
fn short_duration(d: Duration) -> String {
    let m = d.as_secs() / 60;
    if m < 60 { format!("{m}m") } else { format!("{}h {:02}m", m / 60, m % 60) }
}

/// Refreshes the status bar. Called once a second.
pub fn tick(ui: &MainWindow) {
    let Some(lights) = with(|s| {
        let now = Instant::now();
        s.samples.push_back((now, s.health.live_events));
        while s.samples.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(600)) {
            s.samples.pop_front();
        }
        let settings = s.settings.lock().unwrap().clone();
        let mut lights = Vec::new();

        lights.push(if vrclc_core::process::steamvr_running() {
            light("SteamVR", 1, "SteamVR is running")
        } else if vrclc_core::process::openxr_runtime_running() {
            light("OpenXR", 1, "An OpenXR runtime (Monado or WiVRn) is running")
        } else {
            light("SteamVR", 0, "SteamVR isn't running")
        });

        lights.push(match s.game.running_since {
            Some(t) => {
                let d = short_duration(now.duration_since(t));
                light(format!("Game {d}"), 1, format!("VRChat has been running for {d}"))
            }
            None => light("Game", 0, "VRChat isn't running"),
        });

        let h = &s.health;
        lights.push(match h.servers {
            Some(true) => light("Servers", 1, "VRChat's servers are answering"),
            Some(false) => light("Servers", 3, format!("VRChat's servers aren't answering: {}", h.servers_detail)),
            None => light("Servers", 0, "Not signed in yet"),
        });

        // Live connection with a 20-bar graph of the last 10 minutes (30 s each).
        let first = s.samples.front().map(|x| x.1).unwrap_or(h.live_events);
        let minutes = s.samples.front().map(|(t, _)| now.duration_since(*t).as_secs_f32() / 60.0).unwrap_or(0.0).max(1.0);
        let per_min = (h.live_events - first) as f32 / minutes;
        let mut buckets = [0u64; 20];
        let mut prev: Option<u64> = None;
        for (t, n) in &s.samples {
            if let Some(p) = prev {
                let age = now.duration_since(*t).as_secs() as usize / 30;
                if age < 20 {
                    buckets[19 - age] += n.saturating_sub(p);
                }
            }
            prev = Some(*n);
        }
        let peak = buckets.iter().copied().max().unwrap_or(0).max(1) as f32;
        let since = h.live_since.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
        let mut live = if h.live {
            light("Live", 1, format!("Live updates connected since {since} · {per_min:.1} events a minute"))
        } else if h.live_since.is_some() {
            light("Live", 3, format!("Live updates dropped at {since}: {} · retrying", h.live_detail))
        } else {
            light("Live", 0, "Live updates start after you sign in")
        };
        live.graph = ModelRc::new(VecModel::from(buckets.iter().map(|&b| b as f32 / peak).collect::<Vec<f32>>()));
        live.extra = format!("{per_min:.0} avg/min").into();
        lights.push(live);

        let overlay = crate::overlay_ui::status();
        lights.push(match overlay.as_str() {
            o if o.starts_with("Showing in ") => light("Overlay", 1, format!("The VR overlay is showing in {}", &o["Showing in ".len()..])),
            o if o.starts_with("Waiting for ") && o.contains("to be ready") => light("Overlay", 2, o.to_string()),
            "Off" => light("Overlay", 0, "The VR overlay is turned off (Settings)"),
            o if o.starts_with("Waiting for SteamVR") || o.is_empty() => light("Overlay", 0, "Starts when SteamVR, Monado or WiVRn runs"),
            o => light("Overlay", 3, o.to_string()),
        });

        let d = &settings.discord;
        lights.push(if !d.enabled {
            light("Discord", 0, "Rich Presence is off (Settings)")
        } else if d.application_id.trim().is_empty() {
            light("Discord", 2, "Rich Presence needs your Discord application ID (Settings)")
        } else {
            match vrclc_core::discord::connection() {
                vrclc_core::discord::Connection::Connected => light("Discord", 1, "Showing your world on Discord"),
                vrclc_core::discord::Connection::NotRunning => light("Discord", 2, "Discord isn't running"),
                vrclc_core::discord::Connection::Idle => light("Discord", 0, "Nothing to show yet"),
            }
        });

        let g = &s.game;
        lights.push(match &g.log_file {
            Some(f) => {
                let last = g.last_event.map(|t| format!(" · last event {}", t.format("%b %-d %H:%M"))).unwrap_or_default();
                light("Log", if s.game.running_since.is_some() { 1 } else { 0 }, format!("Reading {f}{last}"))
            }
            None => light("Log", 2, "No VRChat log found yet"),
        });

        let up = now.duration_since(s.started).as_secs();
        ui.set_uptime(format!("Uptime {:02}:{:02}:{:02}", up / 3600, up / 60 % 60, up % 60).into());
        ui.set_now_playing(g.video.clone().unwrap_or_default().into());
        lights
    }) else {
        return;
    };
    ui.set_status_lights(ModelRc::new(VecModel::from(lights)));
    tick_clocks(ui);
}

/// The status bar's clocks: local time, and the time in the zone you picked (UI-BAR).
fn tick_clocks(ui: &MainWindow) {
    let local = Local::now();
    ui.set_local_time(format!("{} {}", local.format("%H:%M"), offset_label(local.offset().local_minus_utc())).into());
    let zone = ui.get_clock_zone().to_string();
    ui.set_utc_time(zone_time(&zone, Utc::now()).into());
}

/// "UTC+9", "UTC-3:30", "UTC" for a whole offset in seconds.
fn offset_label(secs: i32) -> String {
    if secs == 0 {
        return "UTC".into();
    }
    let sign = if secs < 0 { '-' } else { '+' };
    let (h, m) = (secs.abs() / 3600, secs.abs() / 60 % 60);
    if m == 0 { format!("UTC{sign}{h}") } else { format!("UTC{sign}{h}:{m:02}") }
}

/// "10:59 JST" in `zone` (a zone name, or "UTC"). Unknown names fall back to UTC.
fn zone_time(zone: &str, now: chrono::DateTime<Utc>) -> String {
    use chrono::Offset;
    let Ok(tz) = zone.parse::<chrono_tz::Tz>() else {
        return format!("{} UTC", now.format("%H:%M"));
    };
    let t = now.with_timezone(&tz);
    let abbr = t.format("%Z").to_string();
    // Zones without a short name report "+09" style; show those as UTC offsets.
    let label = if abbr.starts_with(['+', '-']) || abbr.is_empty() { offset_label(t.offset().fix().local_minus_utc()) } else { abbr };
    format!("{} {label}", t.format("%H:%M"))
}

/// Zone names containing every word of `query` (any case; spaces match underscores).
/// UTC comes first; the old alias names (US/Pacific, Etc/GMT+5…) are left out.
fn zones_matching(query: &str) -> Vec<String> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase().replace(' ', "_")).collect();
    let all = std::iter::once("UTC").chain(chrono_tz::TZ_VARIANTS.iter().map(|z| z.name()).filter(|n| {
        n.contains('/') && !n.starts_with("Etc/") && !n.starts_with("US/") && !n.starts_with("SystemV/") && n.chars().next().is_some_and(|c| c.is_ascii_uppercase())
    }));
    all.filter(|n| {
        let l = n.to_lowercase();
        words.iter().all(|w| l.contains(w.as_str()))
    })
    .map(String::from)
    .collect()
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn zone_labels() {
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 1, 59, 0).unwrap();
        assert_eq!(zone_time("UTC", now), "01:59 UTC");
        assert_eq!(zone_time("Asia/Tokyo", now), "10:59 JST");
        assert_eq!(zone_time("Nowhere/Else", now), "01:59 UTC");
        assert_eq!(zone_time("Asia/Kolkata", now), "07:29 IST");
        assert_eq!(offset_label(-8 * 3600), "UTC-8");
        assert_eq!(offset_label(5 * 3600 + 1800), "UTC+5:30");
    }

    #[test]
    fn zone_search() {
        assert_eq!(zones_matching("")[0], "UTC");
        assert!(zones_matching("new york").contains(&"America/New_York".to_string()));
        assert!(zones_matching("TOKYO") == vec!["Asia/Tokyo".to_string()]);
        assert!(!zones_matching("").iter().any(|z| z.starts_with("US/")));
    }
}
