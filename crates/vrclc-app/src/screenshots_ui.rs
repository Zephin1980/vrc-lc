//! The Screenshots tab: pictures you took, searchable by world and by who was there.

use std::cell::RefCell;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use vrclc_core::History;
use vrclc_core::history::ScreenshotRow;

use crate::{MainWindow, ResultRow};

const LIMIT: usize = 1000;

#[derive(Default)]
struct State {
    history: Option<History>,
    query: String,
    rows: Vec<ScreenshotRow>,
    selected: Option<usize>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn start(ui: &MainWindow) {
    STATE.with(|s| s.borrow_mut().history = History::default_path().and_then(|p| History::open(&p).ok()));
    let weak = ui.as_weak();
    ui.on_shots_search(move |q| {
        STATE.with(|s| s.borrow_mut().query = q.to_string());
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    ui.on_shot_clicked(move |i| {
        STATE.with(|s| s.borrow_mut().selected = Some(i.max(0) as usize));
        if let Some(ui) = weak.upgrade() {
            show_preview(&ui);
        }
    });
    ui.on_open_shot(|| {
        if let Some(path) = selected_path() {
            open_with_desktop(&path);
        }
    });
    let weak = ui.as_weak();
    ui.on_remove_shot(move || {
        if let Some(path) = selected_path() {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                if let Some(h) = s.history.as_mut() {
                    let _ = h.remove_screenshot(&path);
                }
                s.selected = None;
            });
        }
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    ui.on_open_shot_folder(|| {
        if let Some(path) = selected_path() {
            if let Some(dir) = std::path::Path::new(&path).parent() {
                open_with_desktop(&dir.to_string_lossy());
            }
        }
    });
    refresh(ui);
}

fn selected_path() -> Option<String> {
    STATE.with(|s| {
        let s = s.borrow();
        s.selected.and_then(|i| s.rows.get(i)).map(|r| r.path.clone())
    })
}

/// Opens a file or folder in the user's default app.
fn open_with_desktop(path: &str) {
    if let Err(e) = std::process::Command::new("xdg-open").arg(path).spawn() {
        vrclc_core::applog::warn(&format!("xdg-open {path}: {e}"));
    }
}

/// Reloads the list (after a search, or when new screenshots arrive).
pub fn refresh(ui: &MainWindow) {
    let rows = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut rows = s.history.as_ref().and_then(|h| h.screenshots(&s.query, LIMIT).ok()).unwrap_or_default();
        // Pictures deleted or moved since: take them off the list for good.
        let (here, gone): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| std::path::Path::new(&r.path).exists());
        rows = here;
        if let Some(h) = s.history.as_mut() {
            for r in gone {
                let _ = h.remove_screenshot(&r.path);
            }
        }
        // Keep the selection on the same picture if it's still listed.
        let selected_path = s.selected.and_then(|i| s.rows.get(i)).map(|r| r.path.clone());
        s.selected = selected_path.and_then(|p| rows.iter().position(|r| r.path == p));
        s.rows = rows.clone();
        rows
    });
    let list: Vec<ResultRow> = rows
        .iter()
        .map(|r| {
            let who = match r.players.len() {
                0 => String::new(),
                1..=3 => format!(" · {}", r.players.join(", ")),
                n => format!(" · {}, {} and {} more", r.players[0], r.players[1], n - 2),
            };
            ResultRow {
                title: (if r.world_name.is_empty() { "Unknown world" } else { &r.world_name }).into(),
                detail: format!("{}{who}", r.taken_at.format("%b %-d, %Y %H:%M")).into(),
            }
        })
        .collect();
    ui.set_shots(ModelRc::new(VecModel::from(list)));
    show_preview(ui);
}

fn show_preview(ui: &MainWindow) {
    let row = STATE.with(|s| {
        let s = s.borrow();
        s.selected.and_then(|i| s.rows.get(i)).cloned()
    });
    match row {
        Some(r) => {
            ui.set_shot_preview(slint::Image::load_from_path(std::path::Path::new(&r.path)).unwrap_or_default());
            ui.set_shot_title(format!("{} · {}", if r.world_name.is_empty() { "Unknown world" } else { &r.world_name }, r.taken_at.format("%b %-d, %Y %H:%M")).into());
            let detail = if r.players.is_empty() { "Nobody else recorded".to_string() } else { format!("There: {}", r.players.join(", ")) };
            ui.set_shot_detail(detail.into());
            ui.set_shot_has_preview(true);
        }
        None => {
            ui.set_shot_has_preview(false);
            ui.set_shot_title(SharedString::new());
        }
    }
}
