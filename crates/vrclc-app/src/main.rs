//! VRC-LC desktop app.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, NaiveDateTime};
use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use vrclc_core::process::vrchat_running;
use vrclc_core::overlay_protocol::{OverlayEvent, ToastSpot};
use vrclc_core::{Event, History, InstanceVisit, Recorder, Settings, Theme, find_vrchat};

slint::include_modules!();

mod account_ui;
mod details_ui;
mod group_admin_ui;
mod pages_ui;
mod lists;
mod screenshot;
mod tray;
mod brand;
mod instance;
mod prefs_ui;
mod automation_ui;
mod screenshots_ui;
mod overlay_ui;
mod shell_ui;

/// How many game-log rows to show.
const MAX_EVENTS: usize = 500;

struct App {
    /// Your current instance, shared with the Friends tab's "Invite here".
    my_location: Rc<RefCell<Option<String>>>,
    /// The last presence sent to Discord, so unchanged ones aren't resent.
    last_presence: Rc<RefCell<Option<vrclc_core::discord::PresenceInput>>>,
    /// The newest game-log event already sent to the VR overlay.
    overlay_seen: RefCell<Option<(NaiveDateTime, String)>>,
    recorder: Option<Recorder>,
    running: bool,
    /// When VRChat was seen starting (for the status bar).
    running_since: Option<std::time::Instant>,
    first_poll: bool,
    error: Option<String>,
    /// Set when the history file couldn't be opened and history lives in memory only.
    history_warning: Option<String>,
    /// Game-log lines read in the last poll (for the Game Log menu dot).
    new_lines: usize,
}

impl App {
    fn new(my_location: Rc<RefCell<Option<String>>>, last_presence: Rc<RefCell<Option<vrclc_core::discord::PresenceInput>>>) -> Self {
        let mut history_warning = None;
        let history = match History::default_path().map(|p| (History::open(&p), p)) {
            Some((Ok(h), _)) => h,
            Some((Err(e), p)) => {
                history_warning = Some(format!("History isn't being saved ({}: {e})", p.display()));
                History::open_in_memory().expect("in-memory database")
            }
            None => {
                history_warning = Some("History isn't being saved (no home folder)".into());
                History::open_in_memory().expect("in-memory database")
            }
        };
        let recorder = find_vrchat().into_iter().next().map(|install| Recorder::new(history, install));
        Self { my_location, last_presence, overlay_seen: RefCell::new(None), recorder, running: false, running_since: None, first_poll: true, error: None, history_warning, new_lines: 0 }
    }

    /// Imports anything new. Returns true if the window needs redrawing.
    fn poll(&mut self) -> bool {
        let mut changed = std::mem::take(&mut self.first_poll);
        let running = vrchat_running();
        if running != self.running {
            self.running = running;
            self.running_since = running.then(std::time::Instant::now);
            changed = true;
        }
        self.new_lines = 0;
        let Some(rec) = &mut self.recorder else { return changed };
        match rec.sync() {
            Ok(n) => {
                self.new_lines = n;
                changed |= n > 0 || self.error.is_some();
                self.error = None;
            }
            Err(e) => {
                let msg = e.to_string();
                changed |= self.error.as_deref() != Some(msg.as_str());
                self.error = Some(msg);
            }
        }
        changed
    }

    /// The instance to show: the live one while VRChat runs, otherwise the last one visited.
    fn shown_instance(&self, rec: &Recorder) -> Option<InstanceVisit> {
        if self.running {
            let key = rec.current_log_key()?;
            rec.history.current_instance(&key).ok().flatten()
        } else {
            rec.history.recent_instances(1).ok()?.into_iter().next()
        }
    }

    fn show(&self, ui: &MainWindow) {
        let instance = self.recorder.as_ref().and_then(|rec| Some((rec, self.shown_instance(rec)?)));
        *self.my_location.borrow_mut() = instance.as_ref().filter(|_| self.running).map(|(_, inst)| inst.location.raw.clone());
        let presence = instance.as_ref().filter(|_| self.running).map(|(rec, inst)| vrclc_core::discord::PresenceInput {
            location: inst.location.clone(),
            world_name: inst.world_name.clone(),
            players: rec.history.players(inst.id, true).map(|p| p.len()).unwrap_or(0),
            since: inst.joined_at,
        });
        account_ui::set_my_world(ui, presence.as_ref().and_then(|p| p.world_name.clone()));
        if *self.last_presence.borrow() != presence {
            account_ui::update_presence(presence.clone());
            *self.last_presence.borrow_mut() = presence.clone();
        }
        match &presence {
            Some(p) => {
                let region = p.location.region.as_deref().map(|r| format!(" · {}", r.to_uppercase())).unwrap_or_default();
                overlay_ui::set_where(
                    p.world_name.clone().unwrap_or_else(|| "Unknown world".into()),
                    format!("{}{region} · {} here", p.location.access, p.players),
                );
            }
            None => overlay_ui::set_where(String::new(), String::new()),
        }
        match instance {
            Some((rec, inst)) => {
                let name = inst.world_name.as_deref().unwrap_or("Unknown world");
                let title = if self.running { name.to_string() } else { format!("Last visited: {name}") };
                ui.set_world_name(title.into());
                let region = inst.location.region.as_deref().map(|r| format!(", region {r}")).unwrap_or_default();
                ui.set_instance_details(
                    format!(
                        "{} instance #{}{region}, joined {}",
                        inst.location.access,
                        inst.location.instance_name,
                        inst.joined_at.format("%Y-%m-%d %H:%M")
                    )
                    .into(),
                );
                // While VRChat runs, list who is here now; afterwards, everyone who was there.
                let players = rec.history.players(inst.id, self.running).unwrap_or_default();
                let label = if self.running { "Players here" } else { "Players seen" };
                ui.set_players_title(format!("{label} ({})", players.len()).into());
                let rows: Vec<PlayerRow> = players
                    .iter()
                    .map(|p| PlayerRow { name: p.name.clone().into(), since: p.joined_at.format("%H:%M").to_string().into() })
                    .collect();
                ui.set_players(ModelRc::new(VecModel::from(rows)));
            }
            None => {
                ui.set_world_name("Not in a world".into());
                ui.set_instance_details(SharedString::new());
                ui.set_players_title("Players here".into());
                ui.set_players(ModelRc::default());
            }
        }

        let feed = self.recorder.as_ref().and_then(|rec| rec.history.recent_feed(MAX_EVENTS).ok()).unwrap_or_default();
        // Send events newer than the last one the overlay got, oldest first. The first
        // time, only remember where we are, so old history isn't replayed into VR.
        if let Some(newest) = feed.first() {
            let key = |f: &vrclc_core::FeedEvent| (f.time, describe(&f.event));
            let seen = self.overlay_seen.borrow().clone();
            if let Some(seen) = seen {
                let fresh: Vec<_> = feed.iter().take_while(|f| key(f) != seen).take(8).collect();
                if self.running {
                    for f in fresh.iter().rev() {
                        overlay_ui::feed(f.time.format("%H:%M").to_string(), describe(&f.event));
                    }
                    let events: Vec<&Event> = fresh.iter().rev().map(|f| &f.event).collect();
                    let times: Vec<NaiveDateTime> = fresh.iter().rev().map(|f| f.time).collect();
                    let world = presence.as_ref().and_then(|p| p.world_name.clone()).unwrap_or_default();
                    let joined_at = presence.as_ref().map(|p| p.since);
                    if let Some((me, friends, rules)) = account_ui::friends_for_alerts() {
                        for (title, body) in friend_alerts(&events, &times, &me, &friends, joined_at, &world, &rules) {
                            if rules.enabled {
                                brand::notify(title.clone(), body.clone());
                            }
                            overlay_ui::toast(title, body);
                        }
                    }
                }
            }
            *self.overlay_seen.borrow_mut() = Some(key(newest));
        }
        let events: Vec<EventRow> = feed.iter().map(|f| EventRow { time: short_time(f.time).into(), text: describe(&f.event).into() }).collect();
        ui.set_events(ModelRc::new(VecModel::from(events)));
        ui.set_status(self.status().into());
    }

    /// What the status bar shows about the game and its log.
    fn game_state(&self) -> shell_ui::GameState {
        let Some(rec) = &self.recorder else { return shell_ui::GameState { running_since: self.running_since, ..Default::default() } };
        let video = if self.running {
            self.shown_instance(rec).and_then(|inst| rec.history.last_video(inst.id).ok().flatten())
        } else {
            None
        };
        shell_ui::GameState {
            running_since: self.running_since,
            log_file: rec.current_log().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()),
            last_event: rec.history.recent_feed(1).ok().and_then(|f| f.first().map(|e| e.time)),
            video,
        }
    }

    fn status(&self) -> String {
        if let Some(err) = &self.error {
            return format!("Problem: {err}");
        }
        let Some(rec) = &self.recorder else {
            return "VRChat not found. Install it through Steam with Proton, then restart VRC-LC.".into();
        };
        let file = rec.current_log().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let base = match (self.running, file) {
            (true, Some(f)) => format!("VRChat is running · reading {f}"),
            (false, Some(_)) => "VRChat isn't running · showing your history".to_string(),
            (_, None) => format!("No VRChat logs yet in {}", rec.install().log_dir().display()),
        };
        match &self.history_warning {
            Some(w) => format!("{base} · {w}"),
            None => base,
        }
    }
}

/// "14:05" for today, "Nov 3 14:05" for earlier days.
fn short_time(t: NaiveDateTime) -> String {
    if t.date() == Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%b %-d %H:%M").to_string()
    }
}

/// How long after you arrive the game is still announcing who was already there.
const ARRIVAL_WINDOW: chrono::TimeDelta = chrono::TimeDelta::seconds(20);

/// Alerts for friends joining or leaving your instance, from new game-log events (oldest
/// first, with their times). Friends already there when you arrive come as one "Friends
/// here" alert; the leave lines the game writes when *you* leave are ignored.
fn friend_alerts(
    events: &[&Event],
    times: &[NaiveDateTime],
    me: &str,
    friends: &std::collections::HashSet<String>,
    joined_at: Option<NaiveDateTime>,
    world: &str,
    rules: &vrclc_core::settings::NotificationSettings,
) -> Vec<(String, String)> {
    let you_left = events.iter().any(|e| matches!(e, Event::JoiningInstance(_)) || matches!(e, Event::PlayerLeft { user_id, .. } if user_id == me));
    let mut already_here = Vec::new();
    let mut alerts = Vec::new();
    for (event, time) in events.iter().zip(times) {
        match event {
            Event::PlayerJoined { name, user_id } if user_id != me && friends.contains(user_id) && rules.friend_joined_instance => {
                if joined_at.is_some_and(|j| *time <= j + ARRIVAL_WINDOW) {
                    already_here.push(name.clone());
                } else {
                    alerts.push((format!("{name} joined your instance"), world.to_string()));
                }
            }
            Event::PlayerLeft { name, user_id } if user_id != me && friends.contains(user_id) && rules.friend_left_instance && !you_left => {
                alerts.push((format!("{name} left your instance"), world.to_string()));
            }
            _ => {}
        }
    }
    if !already_here.is_empty() {
        let title = match already_here.len() {
            1 => format!("{} is here", already_here[0]),
            n => format!("{n} friends are here"),
        };
        let body = if already_here.len() > 1 { already_here.join(", ") } else { world.to_string() };
        alerts.insert(0, (title, body));
    }
    alerts
}

/// One line of text for the game log.
fn describe(event: &Event) -> String {
    match event {
        Event::JoiningInstance(loc) => format!("Joined an instance ({})", loc.access),
        Event::EnteredWorld { name } => format!("World: {name}"),
        Event::PlayerJoined { name, .. } => format!("{name} joined"),
        Event::PlayerLeft { name, .. } => format!("{name} left"),
        Event::AvatarChanged { player, avatar } => format!("{player} switched to avatar {avatar}"),
        Event::Screenshot { .. } => "Took a screenshot".to_string(),
        Event::VideoPlay { url } => format!("Video: {url}"),
    }
}

/// Shows the overlay and notification settings (on start, and after changes made in VR).
fn show_overlay_settings(ui: &MainWindow, s: &Settings) {
    let o = &s.overlay;
    ui.set_overlay_enabled(o.enabled);
    ui.set_overlay_right_hand(o.hand == vrclc_core::overlay_protocol::Hand::Right);
    ui.set_overlay_panel(o.panel);
    ui.set_overlay_toasts(o.toasts);
    ui.set_overlay_toast_spot(o.toast_spot.index() as i32);
    ui.set_overlay_panel_moved(o.panel_pose.is_some());
    let n = &s.notifications;
    ui.set_notify_enabled(n.enabled);
    ui.set_notify_invites(n.invites);
    ui.set_notify_invite_requests(n.invite_requests);
    ui.set_notify_friend_requests(n.friend_requests);
    ui.set_notify_friend_online(n.friend_online);
    ui.set_notify_friend_offline(n.friend_offline);
    ui.set_notify_friendship(n.friendship_changes);
    ui.set_notify_friend_joined(n.friend_joined_instance);
    ui.set_notify_friend_left(n.friend_left_instance);
}

fn show_automation(ui: &MainWindow, a: &vrclc_core::automation::AutomationSettings) {
    ui.set_restart_after_crash(a.restart_after_crash);
    ui.set_rejoin_after_crash(a.rejoin_after_crash);
    let rows: Vec<ResultRow> = a
        .launch_apps
        .iter()
        .map(|app| ResultRow {
            title: app.command.clone().into(),
            detail: (if app.stop_with_vrchat { "Closes when VRChat exits" } else { "Keeps running after VRChat exits" }).into(),
        })
        .collect();
    ui.set_launch_apps(ModelRc::new(VecModel::from(rows)));
}

fn theme_index(theme: Theme) -> i32 {
    match theme {
        Theme::System => 0,
        Theme::Light => 1,
        Theme::Dark => 2,
    }
}

fn theme_from_index(index: i32) -> Theme {
    match index {
        1 => Theme::Light,
        2 => Theme::Dark,
        _ => Theme::System,
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // Put crashes in the log too (stderr is often nowhere when started from the menu).
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        vrclc_core::applog::warn(&format!(
            "CRASH in thread {thread}: {info}\n{}",
            std::backtrace::Backtrace::force_capture()
        ));
        default_hook(info);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--screenshot") {
        if let Err(e) = screenshot::run(&args[1..]) {
            eprintln!("Screenshot failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Some(path) = vrclc_core::applog::default_path() {
        vrclc_core::applog::init(&path);
    }
    // One copy at a time unless Settings > Running allows more: wake the running one.
    let allow_multiple = Settings::default_path().as_deref().map(Settings::load).unwrap_or_default().allow_multiple;
    if !allow_multiple && instance::wake_running() {
        vrclc_core::applog::info("VRC-LC is already running; showed its window instead");
        return Ok(());
    }
    let ui = MainWindow::new()?;
    // Lets the desktop match the window to vrc-lc.desktop (title-bar and taskbar icon).
    // Needs the platform, so after the window is made, but before it's shown.
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    // Inside Flatpak the desktop file is named after the Flatpak app id.
    let app_id = std::env::var("FLATPAK_ID").unwrap_or_else(|_| "vrc-lc".into());
    if let Err(e) = slint::set_xdg_app_id(app_id) {
        vrclc_core::applog::warn(&format!("couldn't set the app id: {e}"));
    }
    instance::listen(&ui);

    let settings_path = Settings::default_path();
    let settings = Arc::new(Mutex::new(settings_path.as_deref().map(Settings::load).unwrap_or_default()));
    let save_settings = {
        let settings = settings.clone();
        move || {
            if let Some(path) = &settings_path {
                if let Err(e) = settings.lock().unwrap().save(path) {
                    eprintln!("Couldn't save settings to {}: {e}", path.display());
                }
            }
        }
    };
    {
        let s = settings.lock().unwrap();
        ui.set_theme_index(theme_index(s.theme));
        let n = &s.notifications;
        ui.set_notify_enabled(n.enabled);
        ui.set_notify_invites(n.invites);
        ui.set_notify_invite_requests(n.invite_requests);
        ui.set_notify_friend_requests(n.friend_requests);
        ui.set_notify_friend_online(n.friend_online);
        ui.set_notify_friend_offline(n.friend_offline);
        ui.set_notify_friendship(n.friendship_changes);
        ui.set_notify_friend_joined(n.friend_joined_instance);
        ui.set_notify_friend_left(n.friend_left_instance);
    }
    ui.invoke_apply_theme();
    ui.on_theme_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        move |index| {
            settings.lock().unwrap().theme = theme_from_index(index);
            save();
        }
    });
    let last_presence = Rc::new(RefCell::new(None));
    {
        let d = settings.lock().unwrap().discord.clone();
        ui.set_discord_enabled(d.enabled);
        ui.set_discord_app_id(d.application_id.into());
        ui.set_discord_show_private(d.show_private_worlds);
        ui.set_discord_join_button(d.join_button);
    }
    ui.on_discord_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        let last_presence = last_presence.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            {
                let d = &mut settings.lock().unwrap().discord;
                d.enabled = ui.get_discord_enabled();
                d.application_id = ui.get_discord_app_id().trim().to_string();
                d.show_private_worlds = ui.get_discord_show_private();
                d.join_button = ui.get_discord_join_button();
            }
            save();
            account_ui::toast(&ui, "Discord settings saved.");
            // Re-send the current presence under the new settings.
            account_ui::update_presence(last_presence.borrow().clone());
        }
    });
    let names: Vec<SharedString> = ToastSpot::ALL.iter().map(|s| SharedString::from(s.label())).collect();
    ui.set_toast_spot_names(ModelRc::new(VecModel::from(names)));
    show_overlay_settings(&ui, &settings.lock().unwrap());
    ui.on_overlay_test_toast(|| {
        overlay_ui::toast("Test pop-up".into(), "Notifications show up here.".into());
    });
    ui.on_overlay_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let (o, n) = {
                let mut s = settings.lock().unwrap();
                let o = &mut s.overlay;
                o.enabled = ui.get_overlay_enabled();
                o.hand = if ui.get_overlay_right_hand() { vrclc_core::overlay_protocol::Hand::Right } else { vrclc_core::overlay_protocol::Hand::Left };
                o.panel = ui.get_overlay_panel();
                o.toasts = ui.get_overlay_toasts();
                o.toast_spot = ToastSpot::from_index(ui.get_overlay_toast_spot().max(0) as usize);
                (o.clone(), s.notifications.clone())
            };
            save();
            overlay_ui::configure(o, n);
            overlay_ui::tick();
            ui.set_overlay_status(overlay_ui::status().into());
        }
    });
    ui.on_overlay_adjust({
        let weak = ui.as_weak();
        move |on| {
            overlay_ui::adjust(on);
            if let Some(ui) = weak.upgrade() {
                ui.set_overlay_adjusting(on);
            }
        }
    });
    ui.on_overlay_reset_panel({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move || {
            let (o, n) = {
                let mut s = settings.lock().unwrap();
                s.overlay.panel_pose = None;
                (s.overlay.clone(), s.notifications.clone())
            };
            save();
            overlay_ui::configure(o, n);
            if let Some(ui) = weak.upgrade() {
                ui.set_overlay_panel_moved(false);
            }
        }
    });
    // Changes made in VR: save them and show them here.
    overlay_ui::on_event({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move |event| {
            let Some(ui) = weak.upgrade() else { return };
            match event {
                OverlayEvent::Changed { overlay, notifications } => {
                    {
                        let mut s = settings.lock().unwrap();
                        s.overlay = overlay.clone();
                        s.notifications = notifications.clone();
                    }
                    save();
                    show_overlay_settings(&ui, &settings.lock().unwrap());
                    overlay_ui::configure(overlay, notifications);
                }
                OverlayEvent::Adjusting { on } => ui.set_overlay_adjusting(on),
            }
        }
    });
    ui.set_annotate_screenshots(settings.lock().unwrap().screenshots.annotate);
    ui.set_shot_folders(settings.lock().unwrap().screenshots.extra_folders.join("; ").into());
    ui.on_shot_folders_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move |text| {
            let folders: Vec<String> = text.split(';').map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
            settings.lock().unwrap().screenshots.extra_folders = folders.clone();
            save();
            screenshots_ui::set_extra_folders(folders);
            if let Some(ui) = weak.upgrade() {
                screenshots_ui::sync(&ui);
            }
        }
    });
    ui.on_annotate_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        move |on| {
            settings.lock().unwrap().screenshots.annotate = on;
            save();
        }
    });
    show_automation(&ui, &settings.lock().unwrap().automation);
    ui.on_automation_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move |restart, rejoin| {
            {
                let a = &mut settings.lock().unwrap().automation;
                a.restart_after_crash = restart;
                a.rejoin_after_crash = rejoin;
            }
            save();
            if let Some(ui) = weak.upgrade() {
                show_automation(&ui, &settings.lock().unwrap().automation);
            }
        }
    });
    ui.on_add_launch_app({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move |command, stop| {
            let command = command.trim().to_string();
            if command.is_empty() {
                return;
            }
            settings.lock().unwrap().automation.launch_apps.push(vrclc_core::automation::LaunchApp { command, stop_with_vrchat: stop });
            save();
            if let Some(ui) = weak.upgrade() {
                show_automation(&ui, &settings.lock().unwrap().automation);
            }
        }
    });
    ui.on_remove_launch_app({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move |i| {
            {
                let apps = &mut settings.lock().unwrap().automation.launch_apps;
                if (i as usize) < apps.len() {
                    apps.remove(i as usize);
                }
            }
            save();
            if let Some(ui) = weak.upgrade() {
                show_automation(&ui, &settings.lock().unwrap().automation);
            }
        }
    });
    ui.on_notifications_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            {
                let n = &mut settings.lock().unwrap().notifications;
                n.enabled = ui.get_notify_enabled();
                n.invites = ui.get_notify_invites();
                n.invite_requests = ui.get_notify_invite_requests();
                n.friend_requests = ui.get_notify_friend_requests();
                n.friend_online = ui.get_notify_friend_online();
                n.friend_offline = ui.get_notify_friend_offline();
                n.friendship_changes = ui.get_notify_friendship();
                n.friend_joined_instance = ui.get_notify_friend_joined();
                n.friend_left_instance = ui.get_notify_friend_left();
            }
            save();
            let s = settings.lock().unwrap().clone();
            overlay_ui::configure(s.overlay, s.notifications);
        }
    });
    ui.set_run_in_tray(settings.lock().unwrap().run_in_tray);
    ui.set_open_videos_directly(settings.lock().unwrap().open_videos_directly);
    ui.on_open_videos_directly_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        move |on| {
            settings.lock().unwrap().open_videos_directly = on;
            save();
        }
    });
    ui.on_open_now_playing({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                let url = ui.get_now_playing().to_string();
                account_ui::open_video(&ui, &url);
            }
        }
    });
    ui.set_single_instance(!settings.lock().unwrap().allow_multiple);
    ui.on_single_instance_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        move |on| {
            settings.lock().unwrap().allow_multiple = !on;
            save();
        }
    });
    ui.on_run_in_tray_changed({
        let settings = settings.clone();
        let save = save_settings.clone();
        move |on| {
            settings.lock().unwrap().run_in_tray = on;
            save();
        }
    });
    let tray_running = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let my_location = Rc::new(RefCell::new(None));
    shell_ui::start(&ui, settings.clone());
    account_ui::start(&ui, settings.clone(), tray_running.clone(), my_location.clone());

    // With the tray, closing the window hides it and VRC-LC keeps recording; Quit is in
    // the tray menu. Without it (or if no tray is available), closing quits.
    let keep_running = settings.lock().unwrap().run_in_tray;
    ui.window().on_close_requested(move || {
        if keep_running && tray_running.load(std::sync::atomic::Ordering::SeqCst) {
            slint::CloseRequestResponse::HideWindow
        } else {
            vrclc_core::applog::info("window closed, quitting");
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        }
    });

    let app = Rc::new(RefCell::new(App::new(my_location, last_presence)));
    screenshots_ui::set_extra_folders(settings.lock().unwrap().screenshots.extra_folders.clone());
    screenshots_ui::start(&ui);
    prefs_ui::start(&ui);
    app.borrow_mut().poll();
    app.borrow().show(&ui);

    let timer = Timer::default();
    let weak = ui.as_weak();
    let app_for_timer = app.clone();
    let settings_for_timer = settings.clone();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut app = app_for_timer.borrow_mut();
        let annotate = settings_for_timer.lock().unwrap().screenshots.annotate;
        if let Some(rec) = &mut app.recorder {
            rec.annotate_screenshots = annotate;
        }
        let first = app.first_poll;
        if app.poll() {
            app.show(&ui);
            screenshots_ui::refresh(&ui);
            // New game-log lines (not the import at startup) put a dot on Game Log.
            if !first && app.new_lines > 0 {
                shell_ui::mark_new(&ui, "gamelog");
            }
        }
        shell_ui::set_game(app.game_state());
        shell_ui::tick(&ui);
    });

    // Start or stop the VR overlay to match SteamVR.
    {
        let s = settings.lock().unwrap();
        overlay_ui::configure(s.overlay.clone(), s.notifications.clone());
    }
    let overlay_timer = Timer::default();
    let weak = ui.as_weak();
    let app_for_automation = app.clone();
    let settings_for_automation = settings.clone();
    overlay_timer.start(TimerMode::Repeated, Duration::from_secs(3), move || {
        overlay_ui::tick();
        let Some(ui) = weak.upgrade() else { return };
        ui.set_overlay_status(overlay_ui::status().into());
        prefs_ui::refresh(&ui);
        let automation = settings_for_automation.lock().unwrap().automation.clone();
        let app = app_for_automation.borrow();
        let rec = app.recorder.as_ref();
        automation_ui::tick(&ui, &automation, rec.map(|r| r.install()), || {
            rec.and_then(|r| r.history.recent_instances(1).ok()).and_then(|v| v.into_iter().next()).map(|i| i.location.raw)
        });
    });
    overlay_ui::tick();

    ui.show()?;
    let result = slint::run_event_loop_until_quit();
    instance::release();
    vrclc_core::applog::info(&format!("VRC-LC stopped ({})", if result.is_ok() { "normally" } else { "event loop error" }));
    result
}

#[cfg(test)]
mod friend_alert_tests {
    use super::*;
    use std::collections::HashSet;

    fn at(secs: i64) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 2).unwrap().and_hms_opt(20, 0, 0).unwrap() + chrono::TimeDelta::seconds(secs)
    }
    fn joined(name: &str, id: &str) -> Event {
        Event::PlayerJoined { name: name.into(), user_id: id.into() }
    }
    fn left(name: &str, id: &str) -> Event {
        Event::PlayerLeft { name: name.into(), user_id: id.into() }
    }
    fn run(events: &[Event], times: &[i64]) -> Vec<(String, String)> {
        let friends: HashSet<String> = ["usr_a", "usr_b"].iter().map(|s| s.to_string()).collect();
        let refs: Vec<&Event> = events.iter().collect();
        let times: Vec<NaiveDateTime> = times.iter().map(|&s| at(s)).collect();
        friend_alerts(&refs, &times, "usr_me", &friends, Some(at(0)), "Cozy Cabin", &Default::default())
    }

    #[test]
    fn friends_joining_and_leaving_later() {
        let alerts = run(&[joined("Ann", "usr_a"), joined("Stranger", "usr_x"), left("Bea", "usr_b")], &[300, 301, 302]);
        assert_eq!(
            alerts,
            vec![
                ("Ann joined your instance".to_string(), "Cozy Cabin".to_string()),
                ("Bea left your instance".to_string(), "Cozy Cabin".to_string())
            ]
        );
    }

    #[test]
    fn friends_already_there_come_as_one_alert() {
        let alerts = run(&[joined("Me", "usr_me"), joined("Ann", "usr_a"), joined("Bea", "usr_b")], &[0, 1, 2]);
        assert_eq!(alerts, vec![("2 friends are here".to_string(), "Ann, Bea".to_string())]);
    }

    #[test]
    fn leaving_yourself_is_quiet() {
        let alerts = run(&[left("Ann", "usr_a"), left("Me", "usr_me")], &[600, 600]);
        assert!(alerts.is_empty());
    }

    #[test]
    fn settings_turn_them_off() {
        let friends: HashSet<String> = ["usr_a".to_string()].into();
        let rules = vrclc_core::settings::NotificationSettings { friend_joined_instance: false, ..Default::default() };
        let e = joined("Ann", "usr_a");
        assert!(friend_alerts(&[&e], &[at(300)], "usr_me", &friends, Some(at(0)), "", &rules).is_empty());
    }
}
