//! VRC-LC desktop app.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use vrclc_core::process::vrchat_running;
use vrclc_core::{Event, LogTail, Session, Settings, Theme, VrchatInstall, find_vrchat, parse_line};

slint::include_modules!();

/// How many game-log rows to keep on screen.
const MAX_EVENTS: usize = 500;

struct App {
    install: Option<VrchatInstall>,
    tail: Option<LogTail>,
    session: Session,
    /// Newest first.
    events: Vec<EventRow>,
    running: bool,
    error: Option<String>,
}

impl App {
    fn new() -> Self {
        Self {
            install: find_vrchat().into_iter().next(),
            tail: None,
            session: Session::new(),
            events: Vec::new(),
            running: false,
            error: None,
        }
    }

    /// Reads anything new. Returns true if the window needs redrawing.
    fn poll(&mut self) -> bool {
        let mut changed = false;

        let running = vrchat_running();
        if running != self.running {
            self.running = running;
            changed = true;
        }

        let Some(install) = &self.install else { return changed };

        // VRChat starts a new log file each time it launches.
        if let Some(latest) = install.latest_log() {
            if self.tail.as_ref().map(|t| t.path()) != Some(latest.as_path()) {
                if self.tail.is_some() {
                    self.session.end_of_log();
                }
                self.tail = Some(LogTail::new(latest));
                changed = true;
            }
        }
        let Some(tail) = &mut self.tail else { return changed };

        match tail.poll() {
            Ok(lines) => {
                self.error = None;
                for ev in lines.iter().filter_map(|l| parse_line(l)) {
                    self.session.apply(&ev);
                    if let Some(text) = describe(&ev.event) {
                        self.events.insert(0, EventRow { time: ev.time.format("%H:%M").to_string().into(), text: text.into() });
                    }
                    changed = true;
                }
                self.events.truncate(MAX_EVENTS);
            }
            Err(e) => {
                let msg = format!("Can't read the log: {e}");
                changed |= self.error.as_deref() != Some(msg.as_str());
                self.error = Some(msg);
            }
        }
        changed
    }

    fn show(&self, ui: &MainWindow) {
        // While VRChat is closed, the newest log describes the last session, not the present.
        let instance = if self.running { self.session.current() } else { self.session.instances.last() };

        match instance {
            Some(inst) => {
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
                let label = if self.running { "Players here" } else { "Players at the end" };
                ui.set_players_title(format!("{label} ({})", inst.players.len()).into());
                let rows: Vec<PlayerRow> = inst
                    .players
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

        ui.set_events(ModelRc::new(VecModel::from(self.events.clone())));
        ui.set_status(self.status().into());
    }

    fn status(&self) -> String {
        if let Some(err) = &self.error {
            return err.clone();
        }
        let Some(install) = &self.install else {
            return "VRChat not found. Install it through Steam with Proton, then restart VRC-LC.".into();
        };
        let file = self
            .tail
            .as_ref()
            .and_then(|t| t.path().file_name())
            .map(|n| n.to_string_lossy().into_owned());
        match (self.running, file) {
            (true, Some(f)) => format!("VRChat is running · reading {f}"),
            (false, Some(f)) => format!("VRChat isn't running · showing {f}"),
            (_, None) => format!("No VRChat logs yet in {}", install.log_dir().display()),
        }
    }
}

/// One line of text for the game log, or `None` for events not shown there.
fn describe(event: &Event) -> Option<String> {
    Some(match event {
        Event::JoiningInstance(loc) => format!("Joining an instance ({})", loc.access),
        Event::EnteredWorld { name } => format!("World: {name}"),
        Event::PlayerJoined { name, .. } => format!("{name} joined"),
        Event::PlayerLeft { name, .. } => format!("{name} left"),
        Event::AvatarChanged { player, avatar } => format!("{player} switched to avatar {avatar}"),
    })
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
    let ui = MainWindow::new()?;

    let settings_path = Settings::default_path();
    let settings = Rc::new(RefCell::new(settings_path.as_deref().map(Settings::load).unwrap_or_default()));
    ui.set_theme_index(theme_index(settings.borrow().theme));
    ui.invoke_apply_theme();
    ui.on_theme_changed({
        let settings = settings.clone();
        move |index| {
            let mut s = settings.borrow_mut();
            s.theme = theme_from_index(index);
            if let Some(path) = &settings_path {
                if let Err(e) = s.save(path) {
                    eprintln!("Couldn't save settings to {}: {e}", path.display());
                }
            }
        }
    });
    let app = Rc::new(RefCell::new(App::new()));
    app.borrow_mut().poll();
    app.borrow().show(&ui);

    let timer = Timer::default();
    let weak = ui.as_weak();
    let app_for_timer = app.clone();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut app = app_for_timer.borrow_mut();
        if app.poll() {
            app.show(&ui);
        }
    });

    ui.run()
}
