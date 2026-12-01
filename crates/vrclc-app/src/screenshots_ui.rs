//! The Screenshots tab: pictures you took, searchable by world and by who was there.

use std::cell::RefCell;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use vrclc_core::History;
use vrclc_core::history::ScreenshotRow;

use crate::{MainWindow, ResultRow};

const LIMIT: usize = 1000;

#[derive(Default)]
struct State {
    /// Folders besides VRChat's own to check for pictures (from Settings).
    extra_folders: Vec<String>,
    history: Option<History>,
    query: String,
    rows: Vec<ScreenshotRow>,
    selected: Option<usize>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Sets the extra folders from Settings.
pub fn set_extra_folders(folders: Vec<String>) {
    STATE.with(|s| s.borrow_mut().extra_folders = folders);
}

static SYNCING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Checks the screenshot folders against the list in the background, then shows the
/// result: pictures the game log never mentioned appear, moved ones are followed, deleted
/// ones drop off (UI-PAGE-SHOTS-01).
pub fn sync(ui: &MainWindow) {
    use std::sync::atomic::Ordering;
    if SYNCING.swap(true, Ordering::SeqCst) {
        return;
    }
    let mut folders: Vec<std::path::PathBuf> = vrclc_core::find_vrchat().iter().map(|i| i.default_pictures_dir()).collect();
    STATE.with(|s| {
        let s = s.borrow();
        folders.extend(s.extra_folders.iter().filter(|f| !f.trim().is_empty()).map(|f| std::path::PathBuf::from(f.trim())));
        // Wherever pictures on the list live (custom folders VRChat was pointed at).
        if let Some(files) = s.history.as_ref().and_then(|h| h.screenshot_files().ok()) {
            for (path, _) in files {
                if let Some(dir) = std::path::Path::new(&path).parent() {
                    folders.push(dir.to_path_buf());
                }
            }
        }
    });
    folders.sort();
    folders.dedup();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let report = History::default_path().and_then(|p| History::open(&p).ok()).map(|mut h| vrclc_core::screenshots::sync_folders(&mut h, &folders));
        if let Some(r) = &report {
            if r.added + r.moved + r.missing > 0 {
                vrclc_core::applog::info(&format!("screenshot folders: {} found, {} moved, {} gone", r.added, r.moved, r.missing));
            }
        }
        SYNCING.store(false, Ordering::SeqCst);
        let found = report.map(|r| r.added).unwrap_or(0);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                refresh(&ui);
                if found > 0 {
                    crate::shell_ui::mark_new(&ui, "screenshots");
                }
            }
        });
    });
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
    sync(ui);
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
        // Files gone since the last folder check aren't shown; the next check settles them.
        rows.retain(|r| std::path::Path::new(&r.path).exists());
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
