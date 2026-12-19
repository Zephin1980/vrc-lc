//! The pages (UI-PAGE): a sortable, paged table engine (UI-COMP-02), filters, and building
//! each page from what's loaded. Data and actions go through the `Pages` global.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use chrono::{Local, NaiveDate, NaiveDateTime};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};
use vrclc_core::Location;
use vrclc_core::account::Command;
use vrclc_core::api::{FavoriteKind, LimitedUser, Status};
use vrclc_core::friend_history::FriendLogKind;
use vrclc_core::friends::{FriendChange, Presence};
use vrclc_core::images::PictureRequest;
use vrclc_core::local_data::{LocalFavorite, StoredNotification, WornAvatar};

use crate::account_ui::{UiState, duration_words, fav_group_title, fav_groups, place_text, send, toast, with_state};
use crate::details_ui::{Nav, ask, open};
use crate::lists::{ICON_PX, PICTURE_PX, THUMB_PX, initial, picture_key};
use crate::{GameLine, GroupCard, Icons, LocationCard, MainWindow, Pages, PictureCard, TableCell, TableColumn, TableRow, TableView, Tile};

const PER_PAGE: [usize; 4] = [10, 20, 50, 100];

// ------------------------------------------------------------------ state

#[derive(Clone, Debug)]
enum Payload {
    Person { id: String, name: String },
    World { id: String, name: String },
    Group { id: String, name: String },
    Avatar { id: String, name: String },
    FriendLog(i64),
    Moderation { user_id: String, kind: String, name: String },
    Notification(String),
    Video(String),
}

#[derive(Clone)]
struct TState {
    /// Column numbers as the table defines them (not as shown).
    sort: i32,
    asc: bool,
    page: usize,
    per_page: usize,
    /// Columns left to right, by number; empty for the usual order.
    order: Vec<usize>,
    widths: HashMap<usize, f32>,
    /// The order last shown (to turn a clicked position back into a column number).
    shown: Vec<usize>,
    /// The widths last shown, left to right, and which take spare width.
    shown_widths: Vec<(f32, bool)>,
}

impl Default for TState {
    fn default() -> Self {
        Self { sort: 0, asc: false, page: 1, per_page: 20, order: Vec::new(), widths: HashMap::new(), shown: Vec::new(), shown_widths: Vec::new() }
    }
}

/// A table's saved arrangement, or the defaults.
fn load_table(name: &str, default_sort: i32) -> TState {
    let saved = with_state(|st| st.settings.lock().unwrap().tables.get(name).cloned()).flatten();
    match saved {
        Some(l) => TState {
            sort: if l.sort >= 0 { l.sort } else { default_sort },
            asc: l.ascending,
            per_page: if PER_PAGE.contains(&l.per_page) { l.per_page } else { 20 },
            order: l.order,
            widths: l.widths.iter().filter_map(|(k, v)| Some((k.parse().ok()?, *v))).collect(),
            ..Default::default()
        },
        None => TState { sort: default_sort, ..Default::default() },
    }
}

/// Saves a table's arrangement so it's the same next time.
fn save_table(name: &str) {
    let Some(t) = with_p(|p| p.tables.get(name).cloned()) else { return };
    with_state(|st| {
        let mut s = st.settings.lock().unwrap();
        s.tables.insert(
            name.to_string(),
            vrclc_core::settings::TableLayout {
                sort: t.sort,
                ascending: t.asc,
                per_page: t.per_page,
                order: t.order.clone(),
                widths: t.widths.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            },
        );
        crate::shell_ui::save(&s);
    });
}

/// A valid left-to-right order for `n` columns: the saved one with unknown numbers
/// dropped and new columns added at the end.
fn column_order(saved: &[usize], n: usize) -> Vec<usize> {
    let mut order: Vec<usize> = saved.iter().copied().filter(|&i| i < n).collect();
    order.dedup();
    let mut seen = HashSet::new();
    order.retain(|i| seen.insert(*i));
    order.extend((0..n).filter(|i| !seen.contains(i)));
    order
}

/// Where a column dropped at `x` lands, given the shown widths (spare width shared by the
/// stretching columns, as the table lays them out).
fn drop_index(widths: &[(f32, bool)], x: f32, table_width: f32) -> usize {
    let content: f32 = widths.iter().map(|(w, _)| w + 10.0).sum::<f32>() + 20.0;
    let stretchers = widths.iter().filter(|(_, s)| *s).count().max(1) as f32;
    let extra = ((table_width - content) / stretchers).max(0.0);
    let mut left = 11.0;
    for (i, (w, s)) in widths.iter().enumerate() {
        let right = left + w + if *s { extra } else { 0.0 } + 10.0;
        if x < right {
            return i;
        }
        left = right;
    }
    widths.len().saturating_sub(1)
}

#[derive(Default)]
struct PState {
    tables: HashMap<String, TState>,
    /// What each visible row stands for, per table.
    payloads: HashMap<String, Vec<Payload>>,
    queries: HashMap<String, String>,
    favorites_only: HashSet<String>,
    ranges: HashMap<String, (NaiveDate, NaiveDate)>,
    collapsed_game: HashSet<String>,
    game_payloads: Vec<Payload>,
    loc_payloads: Vec<Payload>,
    search_payloads: Vec<Payload>,
    avatar_payloads: Vec<Payload>,
    /// Favorites: selected group (local, index) and edit-mode selection.
    fav_group: (bool, usize),
    fav_selected: HashSet<String>,
    fav_payloads: Vec<(String, Payload)>,
    /// Bulk unfriend selection.
    bulk: HashSet<String>,
}

thread_local! {
    static P: RefCell<PState> = RefCell::new(PState::default());
    static PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The last history read error per page, so a lasting one is logged once.
    static READ_ERRORS: RefCell<HashMap<&'static str, String>> = RefCell::new(HashMap::new());
}

/// A page's history read. A failure would otherwise just look like an empty page, so it
/// goes to the log (once until it changes or the read works again).
fn logged<T: Default, E: std::fmt::Display>(page: &'static str, r: Option<Result<T, E>>) -> T {
    match r {
        Some(Ok(v)) => {
            READ_ERRORS.with(|m| m.borrow_mut().remove(page));
            v
        }
        Some(Err(e)) => {
            let e = e.to_string();
            if READ_ERRORS.with(|m| m.borrow_mut().insert(page, e.clone())).as_deref() != Some(e.as_str()) {
                vrclc_core::applog::warn(&format!("{page} page: couldn't read the history database: {e}"));
            }
            T::default()
        }
        None => T::default(),
    }
}

fn with_p<R>(f: impl FnOnce(&mut PState) -> R) -> R {
    P.with(|p| f(&mut p.borrow_mut()))
}

// ------------------------------------------------------------------ cells

fn cell(kind: i32, text: impl Into<String>) -> TableCell {
    TableCell { kind, text: text.into().into(), ..Default::default() }
}
fn text(s: impl Into<String>) -> TableCell {
    cell(0, s)
}
fn dim(s: impl Into<String>) -> TableCell {
    cell(1, s)
}
fn pill(s: impl Into<String>) -> TableCell {
    cell(2, s)
}
fn name(s: impl Into<String>) -> TableCell {
    cell(6, s)
}
fn colored(s: impl Into<String>, c: Color) -> TableCell {
    TableCell { color: c, ..cell(7, s) }
}
fn status_cell(status: &str, s: impl Into<String>) -> TableCell {
    TableCell { color: status_color(status), ..cell(3, s) }
}
fn pic(img: Option<Image>) -> TableCell {
    TableCell { kind: 4, has_image: img.is_some(), image: img.unwrap_or_default(), ..Default::default() }
}
fn button(icon: Image, tip: &str) -> TableCell {
    TableCell { kind: 5, icon, tooltip: tip.into(), ..Default::default() }
}
fn check(on: bool) -> TableCell {
    cell(9, if on { "1" } else { "0" })
}

fn rgb(hex: u32) -> Color {
    Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn status_color(status: &str) -> Color {
    match status {
        "join me" => rgb(0x3b82f6),
        "active" => rgb(0x22c55e),
        "ask me" => rgb(0xf59e0b),
        "busy" => rgb(0xef4444),
        _ => rgb(0x71717a),
    }
}

fn rank_color(rank: &str) -> Color {
    match rank {
        "Trusted User" => rgb(0xa78bfa),
        "Known User" => rgb(0xf97316),
        "User" => rgb(0x22c55e),
        "New User" => rgb(0x3b82f6),
        _ => rgb(0xa1a1aa),
    }
}

/// A sortable value.
#[derive(Clone, PartialEq, PartialOrd)]
enum Key {
    Num(i64),
    Text(String),
}

fn t(s: &str) -> Key {
    Key::Text(s.to_lowercase())
}
fn n(v: i64) -> Key {
    Key::Num(v)
}
fn time_key(t: Option<NaiveDateTime>) -> Key {
    Key::Num(t.map(|t| t.and_utc().timestamp()).unwrap_or(i64::MIN))
}

struct Col {
    title: &'static str,
    width: f32,
    stretch: bool,
    sortable: bool,
    right: bool,
}

/// Columns this narrow keep their width when a table shrinks to fit.
const SMALL_COLUMN: f32 = 60.0;

/// A column of icon buttons (no title, narrow). Those at the end of a table are pinned to its
/// right edge.
fn is_button_column(c: &Col) -> bool {
    c.title.is_empty() && !c.stretch && c.width <= SMALL_COLUMN
}

const fn col(title: &'static str, width: f32, sortable: bool) -> Col {
    Col { title, width, stretch: false, sortable, right: false }
}
const fn stretch(title: &'static str, width: f32, sortable: bool) -> Col {
    Col { title, width, stretch: true, sortable, right: false }
}

struct Row {
    keys: Vec<Key>,
    cells: Vec<TableCell>,
    dim: bool,
    payload: Payload,
}

fn page_buttons(page: usize, pages: usize) -> Vec<i32> {
    if pages <= 7 {
        return (1..=pages as i32).collect();
    }
    let mut v = vec![1];
    let (a, b) = (page.saturating_sub(2).max(2), (page + 2).min(pages - 1));
    if a > 2 {
        v.push(0);
    }
    v.extend((a..=b).map(|x| x as i32));
    if b < pages - 1 {
        v.push(0);
    }
    v.push(pages as i32);
    v
}

/// Sorts, pages and shows a table.
fn show_table(ui: &MainWindow, tname: &str, cols: &[Col], mut rows: Vec<Row>, default_sort: i32) {
    let known = with_p(|p| p.tables.contains_key(tname));
    if !known {
        let loaded = load_table(tname, default_sort);
        with_p(|p| p.tables.insert(tname.to_string(), loaded));
    }
    let mut st = with_p(|p| p.tables.get(tname).cloned()).unwrap_or_default();
    // Button columns (no title, narrow) stay pinned at the right edge, always in view;
    // the rest can be moved, resized, shrunk and scrolled sideways.
    let first_pinned = cols.iter().rposition(|c| !is_button_column(c)).map_or(0, |i| i + 1);
    let pinned: Vec<usize> = (first_pinned..cols.len()).collect();
    let order: Vec<usize> = column_order(&st.order, cols.len()).into_iter().filter(|i| !pinned.contains(i)).collect();
    let width_of = |i: usize| st.widths.get(&i).copied().unwrap_or(cols[i].width);
    st.shown = order.iter().chain(&pinned).copied().collect();
    st.shown_widths = order.iter().map(|&i| (width_of(i), cols[i].stretch)).collect();
    let sc = st.sort.max(0) as usize;
    if cols.get(sc).is_some_and(|c| c.sortable) {
        rows.sort_by(|a, b| {
            let o = a.keys.get(sc).partial_cmp(&b.keys.get(sc)).unwrap_or(std::cmp::Ordering::Equal);
            if st.asc { o } else { o.reverse() }
        });
    }
    let total = rows.len();
    let pages = total.div_ceil(st.per_page).max(1);
    st.page = st.page.clamp(1, pages);
    with_p(|p| p.tables.insert(tname.to_string(), st.clone()));
    let start = (st.page - 1) * st.per_page;
    let shown: Vec<Row> = rows.into_iter().skip(start).take(st.per_page).collect();
    let payloads: Vec<Payload> = shown.iter().map(|r| r.payload.clone()).collect();
    with_p(|p| p.payloads.insert(tname.to_string(), payloads));
    let view = TableView {
        columns: ModelRc::new(VecModel::from(
            order
                .iter()
                .map(|&i| {
                    let c = &cols[i];
                    TableColumn { title: c.title.into(), width: width_of(i), stretch: c.stretch, sortable: c.sortable, align_right: c.right }
                })
                .collect::<Vec<_>>(),
        )),
        pinned_columns: ModelRc::new(VecModel::from(
            pinned.iter().map(|&i| TableColumn { title: "".into(), width: cols[i].width, stretch: false, sortable: false, align_right: false }).collect::<Vec<_>>(),
        )),
        pinned_width: pinned.iter().map(|&i| cols[i].width + 10.0).sum::<f32>() + if pinned.is_empty() { 0.0 } else { 10.0 },
        rows: ModelRc::new(VecModel::from(
            shown
                .into_iter()
                .map(|r| {
                    // Cells in the columns' order.
                    let (cells, pins): (Vec<TableCell>, Vec<TableCell>) = if r.cells.len() == cols.len() {
                        (order.iter().map(|&i| r.cells[i].clone()).collect(), pinned.iter().map(|&i| r.cells[i].clone()).collect())
                    } else {
                        (r.cells, Vec::new())
                    };
                    // The row's text cells, tab-separated, for right-click > Copy row.
                    let copy = cells.iter().filter(|c| matches!(c.kind, 0..=3 | 6..=8) && !c.text.is_empty()).map(|c| c.text.as_str()).collect::<Vec<_>>().join("\t");
                    TableRow { cells: ModelRc::new(VecModel::from(cells)), pinned: ModelRc::new(VecModel::from(pins)), dim: r.dim, header: false, collapsed: false, copy: copy.into() }
                })
                .collect::<Vec<_>>(),
        )),
        content_width: order.iter().map(|&i| width_of(i) + 10.0).sum::<f32>() + 20.0,
        // The part that doesn't shrink: small columns, spacing and padding.
        fixed_width: order.iter().map(|&i| if width_of(i) <= SMALL_COLUMN { width_of(i) + 10.0 } else { 10.0 }).sum::<f32>() + 20.0,
        sort_column: order.iter().position(|&i| i as i32 == st.sort).map(|p| p as i32).unwrap_or(-1),
        sort_ascending: st.asc,
        page: st.page as i32,
        pages: pages as i32,
        buttons: ModelRc::new(VecModel::from(page_buttons(st.page, pages))),
        per_page_index: PER_PAGE.iter().position(|&x| x == st.per_page).unwrap_or(1) as i32,
        total: total as i32,
    };
    let g = ui.global::<Pages>();
    match tname {
        "feed" => g.set_feed(view),
        "players" => g.set_players(view),
        "friendlog" => g.set_friendlog(view),
        "friendlist" => g.set_friendlist(view),
        "moderation" => g.set_moderation(view),
        "notifications" => g.set_notifications(view),
        _ => {}
    }
}

// ------------------------------------------------------------------ helpers

fn picture(st: &UiState, url: &str, size: u32, wanted: &mut Vec<PictureRequest>) -> Option<Image> {
    if url.is_empty() {
        return None;
    }
    let img = st.pictures.get(&picture_key(url, size)).cloned();
    if img.is_none() {
        wanted.push(PictureRequest { url: url.to_string(), size });
    }
    img
}

fn query(page: &str) -> String {
    with_p(|p| p.queries.get(page).cloned().unwrap_or_default()).to_lowercase()
}

fn matches(q: &str, fields: &[&str]) -> bool {
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(q))
}

fn in_range(page: &str, t: Option<NaiveDateTime>) -> bool {
    match with_p(|p| p.ranges.get(page).copied()) {
        Some((from, to)) => t.is_some_and(|t| t.date() >= from && t.date() <= to),
        None => true,
    }
}

fn favorite_friend(st: &UiState, id: &str) -> bool {
    st.favorites.friends.iter().any(|f| f.favorite_id == id)
}

fn fmt_dt(t: Option<NaiveDateTime>) -> String {
    t.map(|t| t.format("%m/%d %H:%M").to_string()).unwrap_or_default()
}

fn fmt_full(t: Option<NaiveDateTime>) -> String {
    t.map(|t| t.format("%m/%d/%Y, %H:%M:%S").to_string()).unwrap_or_default()
}

fn iso(s: &str) -> Option<NaiveDateTime> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Local).naive_local())
}

/// "VR Pole Dancers · Friends+ (Group name)" for a location.
fn place(st: &UiState, location: &str) -> String {
    let world = Location::parse(location).and_then(|l| st.world_briefs.get(&l.world_id).map(|w| w.name.clone()));
    place_text(location, world.as_deref())
}

fn person_info<'a>(st: &'a UiState, id: &str) -> Option<&'a LimitedUser> {
    st.friends.iter().find(|v| v.friend.user.id == id).map(|v| &v.friend.user).or_else(|| st.user_cache.get(id))
}

fn finish(wanted: Vec<PictureRequest>) {
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
}

// ------------------------------------------------------------------ refreshing

/// Rebuilds the page on screen.
pub fn refresh(ui: &MainWindow) {
    let started = std::time::Instant::now();
    let page = ui.get_page();
    match page.as_str() {
        "feed" => feed(ui),
        "locations" => locations(ui),
        "gamelog" => game_log(ui),
        "players" => players(ui),
        "search" => search(ui),
        "fav-friends" | "fav-worlds" | "fav-avatars" => favorites(ui),
        "social-log" => friend_log(ui),
        "social-list" => friend_list(ui),
        "social-mod" => moderation(ui),
        "notifications" => notifications(ui),
        "my-avatars" => my_avatars(ui),
        _ => {}
    }
    // Pages are rebuilt from the history database; note any that get slow as it grows.
    let took = started.elapsed();
    if took > std::time::Duration::from_millis(50) {
        vrclc_core::applog::info(&format!("slow page: {page} took {} ms to rebuild", took.as_millis()));
    }
}

/// Rebuilds soon, once (updates arrive in bursts).
pub fn refresh_soon(ui: &MainWindow) {
    if PENDING.with(|p| p.replace(true)) {
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(150), move || {
        PENDING.with(|p| p.set(false));
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
}

/// A page was opened: ask for what it needs.
pub fn opened(ui: &MainWindow, page: &str) {
    match page {
        "fav-friends" | "fav-worlds" | "fav-avatars" => {
            let kind = match page {
                "fav-friends" => 0,
                "fav-worlds" => 1,
                _ => 2,
            };
            if ui.global::<Pages>().get_fav_kind() != kind {
                with_p(|p| {
                    p.fav_group = (false, 0);
                    p.fav_selected.clear();
                });
            }
            ui.global::<Pages>().set_fav_kind(kind);
        }
        "social-mod" => send(Command::LoadModerations),
        "notifications" => send(Command::LoadNotifications),
        "screenshots" => crate::screenshots_ui::sync(ui),
        _ => {}
    }
    refresh(ui);
}

pub fn progress(ui: &MainWindow, what: &str, done: usize, total: usize) {
    let text = if done >= total { String::new() } else { format!("{what}… {done}/{total}") };
    ui.global::<Pages>().set_progress(text.into());
    if done >= total {
        refresh_soon(ui);
    }
}

/// Remembers an avatar you switched to (Local History).
pub fn avatar_worn(ui: &MainWindow, id: &str) {
    with_state(|st| {
        let found = st
            .my_avatars
            .iter()
            .find(|a| a.id == id)
            .map(|a| (a.name.clone(), a.author_name.clone(), a.thumbnail_image_url.clone()))
            .or_else(|| st.favorites.avatars.iter().find(|a| a.id == id).map(|a| (a.name.clone(), a.author_name.clone(), a.thumbnail_image_url.clone())))
            .or_else(|| st.avatar.as_ref().filter(|a| a.id == id).map(|a| (a.name.clone(), a.author_name.clone(), a.thumbnail_image_url.clone())));
        let (name, author, picture) = found.unwrap_or_else(|| (id.to_string(), String::new(), String::new()));
        if let Some(h) = st.history.as_mut() {
            let _ = h.record_worn_avatar(&WornAvatar { avatar_id: id.to_string(), name, author, picture, worn_at: None }, Local::now().naive_local());
        }
    });
    refresh_soon(ui);
}

/// Keeps notifications in history so the Notifications page has them.
pub fn store_notifications(list: &[vrclc_core::pipeline::Notification]) {
    with_state(|st| {
        let Some(h) = st.history.as_mut() else { return };
        for n in list {
            let _ = h.store_notification(&StoredNotification {
                id: n.id.clone(),
                time: iso(&n.created_at).or_else(|| Some(Local::now().naive_local())),
                kind: n.kind.clone(),
                sender_id: n.sender_user_id.clone(),
                sender: n.sender_username.clone(),
                message: n.message.clone(),
                details: n.details.clone(),
                state: "new".into(),
            });
        }
    });
}

// ------------------------------------------------------------------ Feed

fn feed(ui: &MainWindow) {
    let types = ui.global::<Pages>().get_feed_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("feed");
    let fav = with_p(|p| p.favorites_only.contains("feed"));
    let rows = with_state(|st| {
        let feed = logged("feed", st.history.as_ref().map(|h| h.recent_friend_feed(5000)));
        feed.into_iter()
            .filter_map(|(time, c)| {
                let (kind, idx, user_id, who, detail) = match &c {
                    FriendChange::Moved { user_id, name, location } => ("GPS", 1, user_id, name, place(st, location)),
                    FriendChange::CameOnline { user_id, name, location } => ("Online", 2, user_id, name, place(st, location)),
                    FriendChange::WentOffline { user_id, name } => ("Offline", 3, user_id, name, String::new()),
                    FriendChange::StatusChanged { user_id, name, status, description } => {
                        let label = Status::from_api(status).map(Status::label).unwrap_or(status.as_str());
                        ("Status", 4, user_id, name, if description.is_empty() { label.to_string() } else { format!("{label} · {description}") })
                    }
                    FriendChange::AvatarChanged { user_id, name, .. } => ("Avatar", 5, user_id, name, "Changed avatar".to_string()),
                    FriendChange::BioChanged { user_id, name, bio } => ("Bio", 6, user_id, name, bio.replace('\n', " ")),
                    _ => return None,
                };
                if !(all || on(idx)) || (fav && !favorite_friend(st, user_id)) || !in_range("feed", Some(time)) || !matches(&q, &[who, &detail]) {
                    return None;
                }
                Some(Row {
                    keys: vec![time_key(Some(time)), t(kind), t(who), t(&detail)],
                    cells: vec![text(fmt_dt(Some(time))), pill(kind), name(who.clone()), text(detail.clone())],
                    dim: false,
                    payload: Payload::Person { id: user_id.clone(), name: who.clone() },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "feed", &[col("Date", 120.0, true), col("Type", 90.0, true), col("User", 200.0, true), stretch("Detail", 200.0, false)], rows, 0);
}

// ------------------------------------------------------------------ Friends Locations

fn locations(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_loc_filter();
    let q = query("locations");
    let mut wanted = Vec::new();
    let (cards, payloads) = with_state(|st| {
        let mut list: Vec<_> = st
            .friends
            .iter()
            .filter(|v| match filter {
                0 => matches!(v.friend.presence, Presence::InGame { .. }),
                1 => favorite_friend(st, &v.friend.user.id) && v.friend.presence != Presence::Offline,
                2 => v.friend.presence == Presence::Website,
                _ => v.friend.presence == Presence::Offline,
            })
            .filter(|v| matches(&q, &[&v.friend.user.display_name, &v.friend.user.status_description, v.world_name.as_deref().unwrap_or("")]))
            .collect();
        list.sort_by_key(|v| v.friend.user.display_name.to_lowercase());
        let mut cards = Vec::new();
        let mut payloads = Vec::new();
        for v in list {
            let u = &v.friend.user;
            let icon = picture(st, u.icon_url(), ICON_PX, &mut wanted);
            let bg = picture(st, &u.banner_url, PICTURE_PX, &mut wanted);
            let place = match &v.friend.presence {
                Presence::InGame { location } => place_text(location, v.world_name.as_deref()),
                Presence::Website => u.platform_name().to_string(),
                Presence::Offline => "Offline".into(),
            };
            cards.push(LocationCard {
                name: u.display_name.clone().into(),
                status: if v.friend.presence == Presence::Offline { "offline".into() } else { u.status.clone().into() },
                note: u.status_description.clone().into(),
                place: place.into(),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                initial: initial(&u.display_name),
                has_background: bg.is_some(),
                background: bg.unwrap_or_default(),
            });
            payloads.push(Payload::Person { id: u.id.clone(), name: u.display_name.clone() });
        }
        (cards, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.loc_payloads = payloads);
    ui.global::<Pages>().set_loc_cards(ModelRc::new(VecModel::from(cards)));
    finish(wanted);
}

// ------------------------------------------------------------------ Game Log

fn game_log(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let types = g.get_game_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("gamelog");
    let fav = with_p(|p| p.favorites_only.contains("gamelog"));
    let collapsed = with_p(|p| p.collapsed_game.clone());
    let (lines, payloads) = with_state(|st| {
        let rows = logged("game log", st.history.as_ref().map(|h| h.game_log(NaiveDateTime::MIN, 5000)));
        let friends: HashSet<&str> = st.friends.iter().map(|v| v.friend.user.id.as_str()).collect();
        let mut lines: Vec<GameLine> = Vec::new();
        let mut payloads = Vec::new();
        let mut current: Option<i64> = None;
        let mut header_at = 0usize;
        let (mut joined, mut friends_n, mut videos) = (HashSet::new(), HashSet::new(), 0);
        let flush = |lines: &mut Vec<GameLine>, at: usize, joined: &HashSet<String>, f: &HashSet<String>, v: usize| {
            if let Some(h) = lines.get_mut(at) {
                h.counts = format!("{} people · {} friends · {} videos", joined.len(), f.len(), v).into();
            }
        };
        for r in rows {
            let kind_id = match r.kind.as_str() {
                "player_joined" => 1,
                "player_left" => 2,
                _ => 3,
            };
            if !(all || on(kind_id)) || !in_range("gamelog", r.time) {
                continue;
            }
            if fav && !favorite_friend(st, &r.user_id) {
                continue;
            }
            let label = if kind_id == 3 { r.detail.clone() } else { r.name.clone() };
            if !matches(&q, &[&label, &r.world_name]) {
                continue;
            }
            if current != Some(r.instance_id) {
                flush(&mut lines, header_at, &joined, &friends_n, videos);
                joined.clear();
                friends_n.clear();
                videos = 0;
                current = Some(r.instance_id);
                header_at = lines.len();
                let access = Location::parse(&r.location).map(|l| l.access.to_string()).unwrap_or_default();
                let key = r.instance_id.to_string();
                lines.push(GameLine {
                    header: true,
                    key: key.as_str().into(),
                    collapsed: collapsed.contains(&key),
                    title: format!("{} · {access}", if r.world_name.is_empty() { "Unknown world" } else { &r.world_name }).into(),
                    time: fmt_full(r.joined_at).into(),
                    ..Default::default()
                });
                payloads.push(Payload::World { id: Location::parse(&r.location).map(|l| l.world_id).unwrap_or_default(), name: r.world_name.clone() });
            }
            if kind_id == 1 {
                joined.insert(r.user_id.clone());
                if friends.contains(r.user_id.as_str()) {
                    friends_n.insert(r.user_id.clone());
                }
            }
            if kind_id == 3 {
                videos += 1;
            }
            if collapsed.contains(&r.instance_id.to_string()) {
                continue;
            }
            lines.push(GameLine {
                time: fmt_dt(r.time).into(),
                kind: ["", "Player joined", "Player left", "Video play"][kind_id].into(),
                kind_id: kind_id as i32 - 1,
                name: label.as_str().into(),
                friend: friends.contains(r.user_id.as_str()),
                ..Default::default()
            });
            payloads.push(if kind_id == 3 { Payload::Video(r.detail.clone()) } else { Payload::Person { id: r.user_id.clone(), name: r.name.clone() } });
        }
        flush(&mut lines, header_at, &joined, &friends_n, videos);
        (lines, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.game_payloads = payloads);
    g.set_game_lines(ModelRc::new(VecModel::from(lines)));
}

// ------------------------------------------------------------------ Player List

fn players(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let mut wanted = Vec::new();
    let mut commands = Vec::new();
    let data = with_state(|st| {
        if !vrclc_core::process::vrchat_running() {
            return None;
        }
        let h = st.history.as_ref()?;
        let inst = h.recent_instances(1).ok()?.into_iter().next()?;
        let players = h.players(inst.id, true).unwrap_or_default();
        let world = st.world_briefs.get(&inst.location.world_id).cloned();
        if world.is_none() {
            commands.push(Command::LoadWorld { world_id: inst.location.world_id.clone() });
        }
        let missing: Vec<String> = players
            .iter()
            .filter(|p| p.user_id.starts_with("usr_") && person_info(st, &p.user_id).is_none() && !st.user_cache_requested.contains(&p.user_id))
            .map(|p| p.user_id.clone())
            .collect();
        for id in &missing {
            st.user_cache_requested.insert(id.clone());
        }
        if !missing.is_empty() {
            commands.push(Command::LoadUserBriefs { user_ids: missing });
        }
        let now = Local::now().naive_local();
        let friend_count = players.iter().filter(|p| st.friends.iter().any(|v| v.friend.user.id == p.user_id)).count();
        let rows: Vec<Row> = players
            .iter()
            .map(|p| {
                let info = person_info(st, &p.user_id);
                let is_friend = st.friends.iter().any(|v| v.friend.user.id == p.user_id);
                let icon = info.and_then(|u| picture(st, u.icon_url(), ICON_PX, &mut wanted));
                let mins = (now - p.joined_at).num_minutes().max(0);
                let rank = info.map(|u| u.trust_rank()).unwrap_or("");
                let mut icons = Vec::new();
                if is_friend {
                    icons.push("♥");
                }
                if info.is_some_and(|u| u.age_verification_status == "18+") {
                    icons.push("18+");
                }
                let platform = info.map(|u| match u.last_platform.as_str() {
                    "standalonewindows" => "PC",
                    "android" => "Android",
                    "ios" => "iOS",
                    _ => "",
                }).unwrap_or("");
                let langs = info.map(|u| u.languages().join(" ").to_uppercase()).unwrap_or_default();
                let note = h.note(&p.user_id).ok().flatten().unwrap_or_default();
                Row {
                    keys: vec![n(0), n(mins), t(&p.name), t(rank), t(""), t(""), t(platform), t(&langs), n(0), t(&note)],
                    cells: vec![
                        pic(icon),
                        text(duration_words(mins)),
                        name(p.name.clone()),
                        colored(rank, rank_color(rank)),
                        status_cell(info.map(|u| u.status.as_str()).unwrap_or(""), info.map(|u| u.status_description.clone()).unwrap_or_default()),
                        text(icons.join(" ")),
                        text(platform),
                        dim(langs),
                        text(info.map(|u| u.bio_links.len()).filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default()),
                        dim(note),
                    ],
                    dim: false,
                    payload: Payload::Person { id: p.user_id.clone(), name: p.name.clone() },
                }
            })
            .collect();
        let w = world.unwrap_or_default();
        let pic_ = picture(st, &w.thumbnail_image_url, THUMB_PX, &mut wanted);
        let mut chips = Vec::new();
        if !w.release_status.is_empty() {
            chips.push(crate::Chip { text: (if w.release_status == "public" { "Public" } else { "Private" }).into(), color: Color::from_argb_u8(0, 0, 0, 0), icon: 0 });
        }
        if let Some(sizes) = st.world_sizes.get(&w.id) {
            for (p, b) in sizes {
                chips.push(crate::Chip { text: format!("{:.2} MB", *b as f64 / 1_048_576.0).into(), color: if p == "PC" { rgb(0x60a5fa) } else { rgb(0x4ade80) }, icon: if p == "PC" { 1 } else { 2 } });
            }
        }
        let since = duration_words((now - inst.joined_at).num_minutes().max(0));
        let region = inst.location.region.clone().unwrap_or_default().to_uppercase();
        let info = vec![
            crate::InfoPair { label: "Capacity".into(), value: (if w.recommended_capacity > 0 { format!("{} ({})", w.recommended_capacity, w.capacity) } else { w.capacity.to_string() }).into() },
            crate::InfoPair { label: "Last updated".into(), value: fmt_full(iso(&w.updated_at)).into() },
            crate::InfoPair { label: "Created".into(), value: fmt_full(iso(&w.created_at)).into() },
        ];
        Some((
            inst.world_name.clone().unwrap_or(w.name.clone()),
            w.author_name.clone(),
            pic_,
            chips,
            format!("{region} · {} · #{}", inst.location.access, inst.location.instance_name),
            format!("{} ({friend_count}) — {since}", players.len()),
            w.description.clone(),
            info,
            rows,
            inst.location.world_id.clone(),
        ))
    })
    .flatten();
    for c in commands {
        send(c);
    }
    match data {
        None => g.set_players_has(false),
        Some((world, author, pic_, chips, instance, count, description, info, rows, world_id)) => {
            g.set_players_has(true);
            g.set_players_world(world.as_str().into());
            g.set_players_author(author.into());
            g.set_players_has_picture(pic_.is_some());
            g.set_players_picture(pic_.unwrap_or_default());
            g.set_players_chips(ModelRc::new(VecModel::from(chips)));
            g.set_players_instance(instance.into());
            g.set_players_count(count.into());
            g.set_players_description(description.into());
            g.set_players_info(ModelRc::new(VecModel::from(info)));
            WORLD_HERE.with(|w| *w.borrow_mut() = (world_id, world));
            show_table(
                ui,
                "players",
                &[
                    col("Avatar", 40.0, false),
                    col("Timer", 80.0, true),
                    col("Display Name", 180.0, true),
                    col("Rank", 110.0, true),
                    stretch("Status", 180.0, false),
                    col("Icons", 60.0, false),
                    col("Platform", 70.0, true),
                    col("Language", 100.0, true),
                    col("Bio links", 70.0, false),
                    col("Note", 140.0, true),
                ],
                rows,
                1,
            );
        }
    }
    finish(wanted);
}

thread_local! {
    /// The world shown on the Player List (for clicking its header).
    static WORLD_HERE: RefCell<(String, String)> = RefCell::new(Default::default());
}

// ------------------------------------------------------------------ Search

fn search(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let tab = g.get_search_tab();
    let by_login = g.get_search_by_login();
    let mut wanted = Vec::new();
    let (tiles, payloads, message) = with_state(|st| {
        let mut items: Vec<(String, String, String, bool, String, Payload)> = match tab {
            0 => {
                let mut people = st.people.clone();
                if by_login {
                    people.sort_by(|a, b| b.last_login.cmp(&a.last_login));
                }
                people
                    .into_iter()
                    .map(|u| {
                        let detail = if u.status_description.is_empty() { u.trust_rank().to_string() } else { format!("{} · {}", u.trust_rank(), u.status_description) };
                        (u.display_name.clone(), detail, u.icon_url().to_string(), true, u.status.clone(), Payload::Person { id: u.id, name: u.display_name })
                    })
                    .collect()
            }
            1 => st
                .worlds
                .iter()
                .map(|w| {
                    let labs = if w.is_labs() { " · Labs" } else { "" };
                    (w.name.clone(), format!("by {} · {} people{labs}", w.author_name, w.occupants), w.thumbnail_image_url.clone(), false, String::new(), Payload::World { id: w.id.clone(), name: w.name.clone() })
                })
                .collect(),
            _ => st
                .group_results
                .iter()
                .map(|gr| {
                    (gr.name.clone(), format!("{}.{} · {} members", gr.short_code, gr.discriminator, gr.member_count), gr.icon_url.clone(), true, String::new(), Payload::Group { id: gr.id.clone(), name: gr.name.clone() })
                })
                .collect(),
        };
        let tiles: Vec<Tile> = items
            .iter_mut()
            .enumerate()
            .map(|(i, (title, detail, url, round, status, _))| {
                let img = picture(st, url, if *round { ICON_PX } else { THUMB_PX }, &mut wanted);
                Tile {
                    title: title.as_str().into(),
                    detail: detail.as_str().into(),
                    has_picture: img.is_some(),
                    picture: img.unwrap_or_default(),
                    round: *round,
                    status: status.as_str().into(),
                    initial: initial(title),
                    col: (i % 3) as i32,
                    row: (i / 3) as i32,
                    ..Default::default()
                }
            })
            .collect();
        let payloads = items.into_iter().map(|x| x.5).collect::<Vec<_>>();
        (tiles, payloads, String::new())
    })
    .unwrap_or_default();
    let rows = tiles.len().div_ceil(3) as i32;
    with_p(|p| p.search_payloads = payloads);
    g.set_search_rows(rows);
    g.set_search_tiles(ModelRc::new(VecModel::from(tiles)));
    g.set_search_message(message.into());
    finish(wanted);
}

// ------------------------------------------------------------------ Favorites

fn fav_kind(ui: &MainWindow) -> (FavoriteKind, &'static str) {
    match ui.global::<Pages>().get_fav_kind() {
        0 => (FavoriteKind::Friend, "friend"),
        1 => (FavoriteKind::World, "world"),
        _ => (FavoriteKind::Avatar, "avatar"),
    }
}

fn favorites(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let (kind, kind_s) = fav_kind(ui);
    let q = query("favorites");
    let sort = g.get_fav_sort();
    let edit = g.get_fav_edit();
    let (sel_local, sel_index) = with_p(|p| p.fav_group);
    let selected = with_p(|p| p.fav_selected.clone());
    let mut wanted = Vec::new();
    let out = with_state(|st| {
        let limit = match kind {
            FavoriteKind::Friend => st.favorites.limits.friend,
            FavoriteKind::World => st.favorites.limits.world,
            FavoriteKind::Avatar => st.favorites.limits.avatar,
        };
        let groups = fav_groups(&st.favorites, kind);
        let count = |name: &str| match kind {
            FavoriteKind::Friend => st.favorites.friends.iter().filter(|f| f.tags.iter().any(|t| t == name)).count(),
            FavoriteKind::World => st.favorites.worlds.iter().filter(|w| w.favorite_group == name).count(),
            FavoriteKind::Avatar => st.favorites.avatars.iter().filter(|a| a.favorite_group == name).count(),
        };
        let vis = |v: &str| match v {
            "public" => "Public",
            "friends" => "Friends",
            _ => "Private",
        };
        let cards: Vec<GroupCard> = groups
            .iter()
            .enumerate()
            .map(|(i, gr)| GroupCard {
                name: fav_group_title(gr).into(),
                count: format!("{}/{limit}", count(&gr.name)).into(),
                visibility: vis(&gr.visibility).into(),
                selected: !sel_local && i == sel_index,
                local: false,
            })
            .collect();
        let mut locals = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
        let worn = if kind == FavoriteKind::Avatar { st.history.as_ref().and_then(|h| h.worn_avatars().ok()).unwrap_or_default() } else { Vec::new() };
        if kind == FavoriteKind::Avatar {
            locals.insert(0, vrclc_core::local_data::LocalGroup { id: -1, kind: "avatar".into(), name: "Local History".into(), count: worn.len() });
        }
        let local_cards: Vec<GroupCard> = locals
            .iter()
            .enumerate()
            .map(|(i, l)| GroupCard {
                name: l.name.as_str().into(),
                count: if l.id == -1 { format!("{}/{}", l.count, vrclc_core::local_data::AVATAR_HISTORY).into() } else { l.count.to_string().into() },
                visibility: (if l.id == -1 { "Avatars you've worn" } else { "On this computer" }).into(),
                selected: sel_local && i == sel_index,
                local: true,
            })
            .collect();
        // The selected group's items: (thing id, title, detail, picture, round, status, time, payload, locked)
        let mut items: Vec<(String, String, String, String, bool, String, Option<NaiveDateTime>, Payload, bool)> = Vec::new();
        let mut title = String::new();
        let (mut group_local, mut visibility) = (false, 0);
        if !sel_local {
            if let Some(gr) = groups.get(sel_index) {
                title = format!("{} {}/{limit}", fav_group_title(gr), count(&gr.name));
                visibility = match gr.visibility.as_str() {
                    "public" => 0,
                    "friends" => 1,
                    _ => 2,
                };
                match kind {
                    FavoriteKind::Friend => {
                        for f in st.favorites.friends.iter().filter(|f| f.tags.contains(&gr.name)) {
                            let v = st.friends.iter().find(|v| v.friend.user.id == f.favorite_id);
                            let (nm, detail, url, status) = match v {
                                Some(v) => (v.friend.user.display_name.clone(), v.friend.user.status_description.clone(), v.friend.user.icon_url().to_string(), if v.friend.presence == Presence::Offline { "offline".to_string() } else { v.friend.user.status.clone() }),
                                None => (f.favorite_id.clone(), "Not on your friends list".into(), String::new(), String::new()),
                            };
                            items.push((f.favorite_id.clone(), nm.clone(), detail, url, true, status, None, Payload::Person { id: f.favorite_id.clone(), name: nm }, false));
                        }
                    }
                    FavoriteKind::World => {
                        for w in st.favorites.worlds.iter().filter(|w| w.favorite_group == gr.name) {
                            items.push((w.id.clone(), w.name.clone(), format!("{} ({})", w.author_name, w.occupants), w.thumbnail_image_url.clone(), false, String::new(), None, Payload::World { id: w.id.clone(), name: w.name.clone() }, false));
                        }
                    }
                    FavoriteKind::Avatar => {
                        for a in st.favorites.avatars.iter().filter(|a| a.favorite_group == gr.name) {
                            items.push((a.id.clone(), a.name.clone(), a.author_name.clone(), a.thumbnail_image_url.clone(), false, String::new(), None, Payload::Avatar { id: a.id.clone(), name: a.name.clone() }, a.release_status == "private"));
                        }
                    }
                }
            }
        } else if let Some(l) = locals.get(sel_index) {
            group_local = true;
            title = format!("{} {}", l.name, l.count);
            if l.id == -1 {
                for a in &worn {
                    items.push((a.avatar_id.clone(), a.name.clone(), a.author.clone(), a.picture.clone(), false, String::new(), a.worn_at, Payload::Avatar { id: a.avatar_id.clone(), name: a.name.clone() }, false));
                }
            } else {
                for f in st.history.as_ref().and_then(|h| h.local_favorites(l.id).ok()).unwrap_or_default() {
                    let payload = match kind {
                        FavoriteKind::Friend => Payload::Person { id: f.thing_id.clone(), name: f.name.clone() },
                        FavoriteKind::World => Payload::World { id: f.thing_id.clone(), name: f.name.clone() },
                        FavoriteKind::Avatar => Payload::Avatar { id: f.thing_id.clone(), name: f.name.clone() },
                    };
                    let status = if kind == FavoriteKind::Friend { st.friends.iter().find(|v| v.friend.user.id == f.thing_id).map(|v| v.friend.user.status.clone()).unwrap_or_default() } else { String::new() };
                    items.push((f.thing_id.clone(), f.name.clone(), f.detail.clone(), f.picture.clone(), kind == FavoriteKind::Friend, status, f.added, payload, false));
                }
            }
        }
        items.retain(|i| matches(&q, &[&i.1, &i.2]));
        match sort {
            0 => items.sort_by_key(|i| i.1.to_lowercase()),
            1 => items.sort_by(|a, b| b.6.cmp(&a.6)),
            _ => items.sort_by_key(|i| (i.5 == "offline" || i.5.is_empty(), i.1.to_lowercase())),
        }
        let cards_out: Vec<PictureCard> = items
            .iter()
            .map(|i| {
                let img = picture(st, &i.3, if i.4 { ICON_PX } else { THUMB_PX }, &mut wanted);
                PictureCard {
                    title: i.1.as_str().into(),
                    detail: i.2.as_str().into(),
                    has_picture: img.is_some(),
                    picture: img.unwrap_or_default(),
                    round: i.4,
                    status: i.5.as_str().into(),
                    initial: initial(&i.1),
                    selected: edit && selected.contains(&i.0),
                    locked: i.8,
                    ..Default::default()
                }
            })
            .collect();
        let payloads: Vec<(String, Payload)> = items.into_iter().map(|i| (i.0, i.7)).collect();
        let mut targets: Vec<SharedString> = groups.iter().map(|gr| SharedString::from(fav_group_title(gr))).collect();
        targets.extend(locals.iter().filter(|l| l.id != -1).map(|l| SharedString::from(format!("Local: {}", l.name))));
        (cards, local_cards, title, cards_out, payloads, targets, group_local, visibility)
    });
    let Some((cards, local_cards, title, cards_out, payloads, targets, group_local, visibility)) = out else { return };
    with_p(|p| p.fav_payloads = payloads);
    g.set_fav_groups(ModelRc::new(VecModel::from(cards)));
    g.set_fav_local_groups(ModelRc::new(VecModel::from(local_cards)));
    g.set_fav_title(title.into());
    g.set_fav_cards(ModelRc::new(VecModel::from(cards_out)));
    g.set_fav_move_targets(ModelRc::new(VecModel::from(targets)));
    g.set_fav_group_local(group_local);
    g.set_fav_group_visibility(visibility);
    g.set_fav_selected_count(with_p(|p| p.fav_selected.len()) as i32);
    finish(wanted);
}

// ------------------------------------------------------------------ Social

fn friend_log(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_friendlog_filter();
    let q = query("friendlog");
    let trash = ui.global::<Icons>().get_trash();
    let rows = with_state(|st| {
        let log = logged("friend log", st.history.as_ref().map(|h| h.friend_log(5000)));
        log.into_iter()
            .filter_map(|e| {
                let (kind, idx, who) = match &e.kind {
                    FriendLogKind::Renamed { from, to } => ("Display name", 1, format!("{from} → {to}")),
                    FriendLogKind::Added => ("New friend", 2, e.display_name.clone()),
                    FriendLogKind::Removed => ("Unfriend", 3, e.display_name.clone()),
                    FriendLogKind::TrustChanged { from, to } => ("Trust level", 4, format!("{}  ({from} → {to})", e.display_name)),
                };
                if (filter != 0 && filter != idx) || !matches(&q, &[&who]) {
                    return None;
                }
                Some(Row {
                    keys: vec![time_key(Some(e.time)), t(kind), t(&who), n(0)],
                    cells: vec![text(fmt_dt(Some(e.time))), pill(kind), name(who), button(trash.clone(), "Delete this entry")],
                    dim: false,
                    payload: if e.id > 0 { Payload::FriendLog(e.id) } else { Payload::Person { id: e.user_id, name: e.display_name } },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "friendlog", &[col("Date", 120.0, true), col("Type", 130.0, true), stretch("User", 250.0, true), col("Action", 60.0, false)], rows, 0);
}

fn friend_list(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let filter = g.get_friendlist_filter();
    let bulk_mode = g.get_bulk_mode();
    let q = query("friendlist");
    let fav = with_p(|p| p.favorites_only.contains("friendlist"));
    let bulk = with_p(|p| p.bulk.clone());
    let remove_icon = ui.global::<Icons>().get_user_minus();
    let mut wanted = Vec::new();
    let rows = with_state(|st| {
        let order: HashMap<&str, usize> = st.me.as_ref().map(|m| m.friends.iter().enumerate().map(|(i, id)| (id.as_str(), i + 1)).collect()).unwrap_or_default();
        let h = st.history.as_ref();
        st.friends
            .iter()
            .filter(|v| match filter {
                1 => matches!(v.friend.presence, Presence::InGame { .. }),
                2 => v.friend.presence == Presence::Website,
                3 => v.friend.presence == Presence::Offline,
                _ => true,
            })
            .filter(|v| !fav || favorite_friend(st, &v.friend.user.id))
            .filter(|v| matches(&q, &[&v.friend.user.display_name, &v.friend.user.status_description]))
            .map(|v| {
                let base = &v.friend.user;
                let u = st.user_cache.get(&base.id).unwrap_or(base);
                let no = order.get(base.id.as_str()).copied().unwrap_or(0);
                let icon = picture(st, base.icon_url(), ICON_PX, &mut wanted);
                let (met, last, together) = h.and_then(|h| h.friend_stats(&base.id).ok()).unwrap_or((0, None, 0));
                let mutual = st.mutual_counts.get(&base.id).copied();
                let status = if v.friend.presence == Presence::Offline { "offline" } else { base.status.as_str() };
                let langs = u.languages().join(" ").to_uppercase();
                let last_activity = iso(&u.last_activity);
                let last_login = iso(&u.last_login);
                let joined = NaiveDate::parse_from_str(&u.date_joined, "%Y-%m-%d").ok();
                let mut keys = vec![
                    n(no as i64),
                    n(0),
                    t(&base.display_name),
                    t(base.trust_rank()),
                    t(&base.status_description),
                    t(&langs),
                    n(u.bio_links.len() as i64),
                    n(met as i64),
                    n(together),
                    time_key(last),
                    n(mutual.map(|m| m as i64).unwrap_or(-1)),
                    time_key(last_activity),
                    time_key(last_login),
                    Key::Text(u.date_joined.clone()),
                    n(0),
                ];
                let mut cells = vec![
                    dim(if no > 0 { no.to_string() } else { String::new() }),
                    pic(icon),
                    name(base.display_name.clone()),
                    colored(base.trust_rank(), rank_color(base.trust_rank())),
                    status_cell(status, base.status_description.clone()),
                    dim(langs),
                    text(if u.bio_links.is_empty() { String::new() } else { u.bio_links.len().to_string() }),
                    text(if met > 0 { met.to_string() } else { String::new() }),
                    text(if together > 0 { duration_words(together) } else { String::new() }),
                    text(fmt_full(last)),
                    text(mutual.map(|m| m.to_string()).unwrap_or_default()),
                    text(fmt_full(last_activity)),
                    text(fmt_full(last_login)),
                    text(joined.map(|d| d.to_string()).unwrap_or_default()),
                    button(remove_icon.clone(), "Unfriend…"),
                ];
                if bulk_mode {
                    keys.insert(0, n(0));
                    cells.insert(0, check(bulk.contains(&base.id)));
                }
                Row { keys, cells, dim: false, payload: Payload::Person { id: base.id.clone(), name: base.display_name.clone() } }
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let mut cols = vec![
        col("No.", 50.0, true),
        col("Avatar", 40.0, false),
        col("Display Name", 160.0, true),
        col("Rank", 110.0, true),
        col("Status", 200.0, true),
        col("Language", 90.0, true),
        col("Bio Links", 70.0, true),
        col("Join Count", 85.0, true),
        col("Time Together", 110.0, true),
        col("Last Seen", 150.0, true),
        col("Mutual Friends", 110.0, true),
        col("Last Activity", 150.0, true),
        col("Last Login", 150.0, true),
        col("Date Joined", 100.0, true),
        col("Unfriend", 70.0, false),
    ];
    if bulk_mode {
        cols.insert(0, col("", 30.0, false));
    }
    let default_sort = if bulk_mode { 1 } else { 0 };
    show_table(ui, "friendlist", &cols, rows, default_sort);
    g.set_bulk_count(with_p(|p| p.bulk.len()) as i32);
    finish(wanted);
}

fn moderation(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_moderation_filter();
    let q = query("moderation");
    let trash = ui.global::<Icons>().get_trash();
    let kinds = ["", "block", "mute", "unmute", "muteChat", "hideAvatar", "showAvatar"];
    let rows = with_state(|st| {
        st.moderations
            .iter()
            .filter(|m| filter == 0 || kinds.get(filter as usize).is_some_and(|k| *k == m.kind))
            .filter(|m| matches(&q, &[&m.target_display_name, &m.source_display_name]))
            .map(|m| {
                let label = match m.kind.as_str() {
                    "block" => "Block",
                    "mute" => "Mute",
                    "unmute" => "Unmute",
                    "muteChat" => "Mute chat",
                    "unmuteChat" => "Unmute chat",
                    "hideAvatar" => "Hide avatar",
                    "showAvatar" => "Show avatar",
                    "interactOff" => "Interact off",
                    "interactOn" => "Interact on",
                    k => k,
                };
                let when = iso(&m.created);
                Row {
                    keys: vec![time_key(when), t(label), t(&m.source_display_name), t(&m.target_display_name), n(0)],
                    cells: vec![text(fmt_dt(when)), pill(label), text(m.source_display_name.clone()), name(m.target_display_name.clone()), button(trash.clone(), "Undo this")],
                    dim: false,
                    payload: Payload::Moderation { user_id: m.target_user_id.clone(), kind: m.kind.clone(), name: m.target_display_name.clone() },
                }
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "moderation", &[col("Date", 120.0, true), col("Type", 120.0, true), col("Source", 180.0, true), stretch("Target", 200.0, true), col("Action", 60.0, false)], rows, 0);
}

fn notifications(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_notifications_filter();
    let q = query("notifications");
    let icons = ui.global::<Icons>();
    let (accept, decline, trash, eye, mail) = (icons.get_check(), icons.get_close(), icons.get_trash(), icons.get_eye(), icons.get_mail());
    let rows = with_state(|st| {
        let list = logged("notifications", st.history.as_ref().map(|h| h.notifications(2000)));
        list.into_iter()
            .filter_map(|n_| {
                let (label, idx) = notification_kind(&n_.kind);
                let world = n_.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let location = n_.details.get("worldId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let full = as_notification(&n_);
                let group = full
                    .group()
                    .map(|(_, name)| name)
                    .or_else(|| n_.details.get("groupName").and_then(|v| v.as_str()).map(str::to_string))
                    .unwrap_or_default();
                let answers = full.responses();
                let offers = |t: &str| answers.iter().any(|(k, _)| k == t);
                let message = match n_.kind.as_str() {
                    "invite" if !location.is_empty() => {
                        let access = Location::parse(&location).map(|l| format!(" · {}", l.access)).unwrap_or_default();
                        format!("{world}{access}")
                    }
                    _ if !n_.message.is_empty() => n_.message.clone(),
                    _ => world.clone(),
                };
                if (filter != 0 && filter != idx) || !matches(&q, &[&n_.sender, &message, &group]) {
                    return None;
                }
                let done = n_.state == "done";
                let read = n_.state == "read";
                let can_answer = !done && (matches!(n_.kind.as_str(), "invite" | "requestInvite" | "friendRequest") || offers("accept"));
                let can_decline = !done && (!full.is_v2() || offers("decline"));
                Some(Row {
                    // One line in the table; the whole message is in the details window.
                    keys: vec![time_key(n_.time), t(label), t(&n_.sender), t(&group), t(&message), n(0), n(0), n(0), n(0)],
                    cells: vec![
                        text(fmt_dt(n_.time)),
                        pill(label),
                        name(n_.sender.clone()),
                        name(group),
                        text(one_line(&message)),
                        if can_answer { button(accept.clone(), "Accept / reply") } else { text("") },
                        if can_decline { button(decline.clone(), "Decline") } else { text("") },
                        if done {
                            dim("Done")
                        } else if read {
                            button(mail.clone(), "Mark unread")
                        } else {
                            button(eye.clone(), "Mark read")
                        },
                        button(trash.clone(), "Delete"),
                    ],
                    dim: done || read,
                    payload: Payload::Notification(n_.id.clone()),
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(
        ui,
        "notifications",
        &[col("Date", 120.0, true), col("Type", 120.0, true), col("User", 160.0, true), col("Group", 140.0, true), stretch("Message", 240.0, true), col("", 30.0, false), col("", 30.0, false), col("", 40.0, false), col("", 30.0, false)],
        rows,
        0,
    );    show_note(ui);
}

/// Line breaks and runs of spaces as single spaces, so a table row stays one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

thread_local! {
    /// The notification open in the details window.
    static OPEN_NOTE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Opens a notification's details window; opening it marks it read.
fn open_note(ui: &MainWindow, id: &str) {
    with_state(|st| {
        if let Some(h) = st.history.as_mut()
            && h.notifications(5000).ok().and_then(|v| v.into_iter().find(|x| x.id == id)).is_some_and(|n_| n_.state == "new")
        {
            let _ = h.set_notification_state(id, "read");
        }
    });
    OPEN_NOTE.with(|o| *o.borrow_mut() = Some(id.to_string()));
    ui.global::<Pages>().set_note_open(true);
    refresh(ui);
    crate::account_ui::show_notices(ui);
}

/// Fills the details window from the open notification, or closes it if that's gone.
fn show_note(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    if !g.get_note_open() {
        return;
    }
    let Some(id) = OPEN_NOTE.with(|o| o.borrow().clone()) else { return };
    let mut wanted = Vec::new();
    let view = with_state(|st| {
        let n_ = st.history.as_ref().and_then(|h| h.notifications(5000).ok()).and_then(|v| v.into_iter().find(|x| x.id == id))?;
        Some(note_view(st, &n_, &mut wanted))
    })
    .flatten();
    finish(wanted);
    match view {
        Some(v) => g.set_note(v),
        None => g.set_note_open(false),
    }
}

fn note_view(st: &UiState, n_: &StoredNotification, wanted: &mut Vec<PictureRequest>) -> crate::NoteView {
    let full = as_notification(n_);
    let d = |k: &str| n_.details.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let inner = |k: &str| n_.details.pointer(&format!("/details/{k}")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (label, _) = notification_kind(&n_.kind);
    let group = full.group().map(|(_, name)| name).filter(|n| !n.is_empty()).or_else(|| Some(d("groupName")).filter(|n| !n.is_empty())).unwrap_or_default();
    // Newer notifications have their own title and message; older ones only a message,
    // and invites carry their note in the details.
    let (title, mut message) = if full.is_v2() { (d("title"), d("message")) } else { (String::new(), n_.message.clone()) };
    if message.is_empty() && title.is_empty() {
        message = n_.message.clone();
    }
    for k in ["inviteMessage", "requestMessage", "responseMessage"] {
        let extra = [d(k), inner(k)].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
        if !extra.is_empty() && !message.contains(&extra) {
            message = if message.is_empty() { extra } else { format!("{message}\n\n{extra}") };
        }
    }
    let world = [d("worldName"), inner("worldName")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let location = [d("worldId"), inner("worldId")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let place = if location.is_empty() {
        String::new()
    } else {
        let access = Location::parse(&location).map(|l| format!(" · {}", l.access)).unwrap_or_default();
        format!("{}{access}", if world.is_empty() { "A world" } else { world.as_str() })
    };
    let image_url = d("imageUrl");
    let pic = picture(st, &image_url, PICTURE_PX, wanted);
    let done = n_.state == "done";
    let answers = full.responses();
    let offers = |t: &str| answers.iter().any(|(k, _)| k == t);
    let accept_label = if done {
        ""
    } else {
        match n_.kind.as_str() {
            "invite" => "Join",
            "requestInvite" => "Invite them",
            "friendRequest" => "Accept",
            _ if offers("accept") => "Accept",
            _ => "",
        }
    };
    let decline_label = if done || (full.is_v2() && !offers("decline")) {
        ""
    } else if matches!(n_.kind.as_str(), "invite" | "requestInvite" | "friendRequest") || full.is_v2() {
        "Decline"
    } else {
        "Dismiss"
    };
    crate::NoteView {
        kind: label.into(),
        date: fmt_full(n_.time).into(),
        sender: if n_.sender_id.is_empty() { String::new() } else { n_.sender.clone() }.into(),
        group: if full.group().is_some() { if group.is_empty() { "Group".to_string() } else { group } } else { String::new() }.into(),
        title: title.into(),
        message: message.trim().to_string().into(),
        place: place.into(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        state: match n_.state.as_str() {
            "done" => "Done",
            "read" => "Read",
            _ => "New",
        }
        .into(),
        accept_label: accept_label.into(),
        decline_label: decline_label.into(),
        read: n_.state == "read",
        done,
    }
}

/// A notification kind's label and its place in the Type filter.
fn notification_kind(kind: &str) -> (&'static str, i32) {
    match kind {
        "invite" => ("Invite", 1),
        "requestInvite" => ("Invite request", 2),
        "friendRequest" => ("Friend request", 3),
        "group.invite" | "group.joinRequest" => ("Group invite", 4),
        "group.announcement" | "group.post" => ("Group announcement", 5),
        "group.event.created" | "group.event.starting" | "event.announcement" => ("Group event", 6),
        k if k.starts_with("group") => ("Group change", 7),
        _ => ("Other", 8),
    }
}

/// A stored notification back in the API's shape (for its group and answers).
fn as_notification(n: &StoredNotification) -> vrclc_core::pipeline::Notification {
    vrclc_core::pipeline::Notification {
        id: n.id.clone(),
        kind: n.kind.clone(),
        sender_user_id: n.sender_id.clone(),
        sender_username: n.sender.clone(),
        message: n.message.clone(),
        details: n.details.clone(),
        created_at: String::new(),
    }
}

// ------------------------------------------------------------------ My Avatars

fn my_avatars(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let filter = g.get_avatar_filter();
    let q = query("avatars");
    let mut wanted = Vec::new();
    let (cards, payloads) = with_state(|st| {
        let current = st.me.as_ref().map(|m| m.current_avatar.clone()).unwrap_or_default();
        let mut list: Vec<_> = st
            .my_avatars
            .iter()
            .filter(|a| match filter {
                1 => a.release_status == "public",
                2 => a.release_status != "public",
                _ => true,
            })
            .filter(|a| matches(&q, &[&a.name]))
            .collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut cards = Vec::new();
        let mut payloads = Vec::new();
        for a in list {
            let img = picture(st, &a.thumbnail_image_url, THUMB_PX, &mut wanted);
            cards.push(PictureCard {
                title: a.name.as_str().into(),
                detail: (if a.release_status == "public" { "Public" } else { "Private" }).into(),
                has_picture: img.is_some(),
                picture: img.unwrap_or_default(),
                pc: a.unity_packages.iter().any(|p| p.platform == "standalonewindows"),
                android: a.unity_packages.iter().any(|p| p.platform == "android"),
                current: a.id == current,
                locked: a.release_status != "public",
                initial: initial(&a.name),
                ..Default::default()
            });
            payloads.push(Payload::Avatar { id: a.id.clone(), name: a.name.clone() });
        }
        (cards, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.avatar_payloads = payloads);
    g.set_avatar_cards(ModelRc::new(VecModel::from(cards)));
    finish(wanted);
}

// ------------------------------------------------------------------ actions

fn open_payload(ui: &MainWindow, p: Payload) {
    if let Payload::Video(url) = &p {
        crate::account_ui::open_video(ui, url);
        return;
    }
    let nav = match p {
        Payload::Person { id, name } => Nav::Person { id, name },
        Payload::World { id, name } if !id.is_empty() => Nav::World { id, name },
        Payload::Group { id, name } => Nav::Group { id, name },
        Payload::Avatar { id, name } => Nav::Avatar { id, name },
        Payload::Moderation { user_id, name, .. } => Nav::Person { id: user_id, name },
        _ => return,
    };
    open(ui, nav, false);
}

fn payload(table: &str, row: i32) -> Option<Payload> {
    with_p(|p| p.payloads.get(table).and_then(|v| v.get(row.max(0) as usize).cloned()))
}

pub fn start(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let weak = ui.as_weak();
    g.on_table_sort(move |table, c| {
        with_p(|p| {
            let s = p.tables.entry(table.to_string()).or_default();
            let c = s.shown.get(c.max(0) as usize).map(|&i| i as i32).unwrap_or(c);
            if s.sort == c {
                s.asc = !s.asc;
            } else {
                s.sort = c;
                s.asc = false;
            }
        });
        save_table(&table);
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    // Column layout: resize and move (item 5), remembered per table.
    let weak = ui.as_weak();
    g.on_table_resize(move |table, c, w| {
        with_p(|p| {
            let s = p.tables.entry(table.to_string()).or_default();
            let Some(&i) = s.shown.get(c.max(0) as usize) else { return };
            if w < 0.0 {
                s.widths.remove(&i);
            } else {
                s.widths.insert(i, w.round().max(30.0));
            }
        });
        save_table(&table);
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_table_move(move |table, c, x, table_width| {
        let moved = with_p(|p| {
            let s = p.tables.entry(table.to_string()).or_default();
            let from = c.max(0) as usize;
            if from >= s.shown.len() {
                return false;
            }
            let to = drop_index(&s.shown_widths, x, table_width);
            if to == from {
                return false;
            }
            let mut order = s.shown.clone();
            let col = order.remove(from);
            order.insert(to.min(order.len()), col);
            s.order = order;
            true
        });
        if moved {
            save_table(&table);
            if let Some(ui) = weak.upgrade() {
                refresh(&ui);
            }
        }
    });
    let weak = ui.as_weak();
    g.on_table_go(move |table, page| {
        with_p(|p| p.tables.entry(table.to_string()).or_default().page = page.max(1) as usize);
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_table_per_page(move |table, i| {
        with_p(|p| {
            let s = p.tables.entry(table.to_string()).or_default();
            s.per_page = PER_PAGE.get(i.max(0) as usize).copied().unwrap_or(20);
            s.page = 1;
        });
        save_table(&table);
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_table_row(move |table, row| {
        let Some(ui) = weak.upgrade() else { return };
        if table == "notifications" {
            if let Some(Payload::Notification(id)) = payload(&table, row) {
                open_note(&ui, &id);
            }
            return;
        }
        if table == "friendlog" {
            return;
        }
        if let Some(p) = payload(&table, row) {
            open_payload(&ui, p);
        }
    });
    let weak = ui.as_weak();
    g.on_table_cell(move |table, row, c| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(p) = payload(&table, row) else { return };
        // The column as the table defines it, wherever it's been moved to.
        let c = with_p(|p| p.tables.get(table.as_str()).and_then(|s| s.shown.get(c.max(0) as usize).copied())).map(|i| i as i32).unwrap_or(c);
        cell_clicked(&ui, &table, c, p);
    });
    // Filters
    let weak = ui.as_weak();
    g.on_set_range(move |page, fy, fm, fd, ty, tm, td| {
        let (Some(a), Some(b)) = (NaiveDate::from_ymd_opt(fy, fm as u32, fd as u32), NaiveDate::from_ymd_opt(ty, tm as u32, td as u32)) else { return };
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        with_p(|p| p.ranges.insert(page.to_string(), (from, to)));
        if let Some(ui) = weak.upgrade() {
            let text: SharedString = format!("{} – {}", from.format("%m/%d"), to.format("%m/%d")).into();
            if page == "feed" {
                ui.global::<Pages>().set_feed_range(text);
            } else {
                ui.global::<Pages>().set_game_range(text);
            }
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_clear_range(move |page| {
        with_p(|p| p.ranges.remove(page.as_str()));
        if let Some(ui) = weak.upgrade() {
            if page == "feed" {
                ui.global::<Pages>().set_feed_range(SharedString::new());
            } else {
                ui.global::<Pages>().set_game_range(SharedString::new());
            }
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_set_favorites_only(move |page, on| {
        with_p(|p| {
            if on {
                p.favorites_only.insert(page.to_string());
            } else {
                p.favorites_only.remove(page.as_str());
            }
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_set_query(move |page, q| {
        with_p(|p| {
            p.queries.insert(page.to_string(), q.to_string());
            if let Some(s) = p.tables.get_mut(page.as_str()) {
                s.page = 1;
            }
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_feed_type(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Pages>();
        let mut v: Vec<bool> = (0..7).map(|k| slint::Model::row_data(&g.get_feed_types(), k).unwrap_or(false)).collect();
        toggle_types(&mut v, i as usize);
        g.set_feed_types(ModelRc::new(VecModel::from(v)));
        refresh(&ui);
    });
    let weak = ui.as_weak();
    g.on_game_type(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Pages>();
        let mut v: Vec<bool> = (0..4).map(|k| slint::Model::row_data(&g.get_game_types(), k).unwrap_or(false)).collect();
        toggle_types(&mut v, i as usize);
        g.set_game_types(ModelRc::new(VecModel::from(v)));
        refresh(&ui);
    });
    let weak = ui.as_weak();
    g.on_filter_changed(move |_, _| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_note_action({
        let weak = ui.as_weak();
        move |c| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(id) = OPEN_NOTE.with(|o| o.borrow().clone()) else { return };
            // Answering, deleting or going to the sender or group closes the window.
            if c != 7 {
                ui.global::<Pages>().set_note_open(false);
            }
            notification_action(&ui, &id, c);
        }
    });
    g.on_mark_all_read(move || {
        if let Some(ui) = weak.upgrade() {
            mark_all_notifications_read(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_refresh(move |what| {
        match what.as_str() {
            "moderation" => send(Command::LoadModerations),
            "notifications" => send(Command::LoadNotifications),
            "avatars" => send(Command::LoadMyAvatars),
            _ => {}
        }
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    // Locations, Game Log, Search, Avatars clicks
    let weak = ui.as_weak();
    g.on_loc_filter_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_loc_clicked(move |i| {
        if let (Some(ui), Some(p)) = (weak.upgrade(), with_p(|p| p.loc_payloads.get(i.max(0) as usize).cloned())) {
            open_payload(&ui, p);
        }
    });
    let weak = ui.as_weak();
    g.on_game_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let line = slint::Model::row_data(&ui.global::<Pages>().get_game_lines(), i.max(0) as usize);
        if let Some(l) = line.filter(|l| l.header) {
            with_p(|p| {
                let k = l.key.to_string();
                if !p.collapsed_game.remove(&k) {
                    p.collapsed_game.insert(k);
                }
            });
            refresh(&ui);
            return;
        }
        if let Some(p) = with_p(|p| p.game_payloads.get(i.max(0) as usize).cloned()) {
            open_payload(&ui, p);
        }
    });
    let weak = ui.as_weak();
    g.on_players_world_clicked(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (id, name) = WORLD_HERE.with(|w| w.borrow().clone());
        if !id.is_empty() {
            open(&ui, Nav::World { id, name }, false);
        }
    });
    let weak = ui.as_weak();
    g.on_search(move |tab, q| {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        if tab == 2 {
            crate::account_ui::search(Command::SearchGroups { query: q });
        } else {
            let labs = weak.upgrade().map(|ui| ui.global::<Pages>().get_search_labs()).unwrap_or(false);
            crate::account_ui::search(Command::Search { query: q, include_labs: labs });
        }
    });
    let weak = ui.as_weak();
    g.on_search_clear(move || {
        with_state(|st| {
            st.people.clear();
            st.worlds.clear();
            st.group_results.clear();
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_search_tab_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Pages>().set_search_scroll(0.0);
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_search_option_changed(move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_search_clicked(move |i| {
        if let (Some(ui), Some(p)) = (weak.upgrade(), with_p(|p| p.search_payloads.get(i.max(0) as usize).cloned())) {
            open_payload(&ui, p);
        }
    });
    let weak = ui.as_weak();
    g.on_avatar_clicked(move |i| {
        if let (Some(ui), Some(p)) = (weak.upgrade(), with_p(|p| p.avatar_payloads.get(i.max(0) as usize).cloned())) {
            open_payload(&ui, p);
        }
    });
    connect_favorites(ui);
    connect_social(ui);
}

/// "All" turns the others off; turning everything off goes back to All.
fn toggle_types(v: &mut [bool], i: usize) {
    if i == 0 {
        v.iter_mut().for_each(|x| *x = false);
        v[0] = true;
    } else {
        v[i] = !v[i];
        v[0] = false;
        if !v.iter().any(|x| *x) {
            v[0] = true;
        }
    }
}

fn cell_clicked(ui: &MainWindow, table: &str, c: i32, p: Payload) {
    match (table, p) {
        ("friendlog", Payload::FriendLog(id)) => {
            with_state(|st| {
                if let Some(h) = st.history.as_mut() {
                    let _ = h.delete_friend_log(id);
                }
            });
            refresh(ui);
        }
        ("friendlist", Payload::Person { id, name }) => {
            let bulk_mode = ui.global::<Pages>().get_bulk_mode();
            let last = if bulk_mode { 15 } else { 14 };
            if bulk_mode && c == 0 {
                with_p(|p| {
                    if !p.bulk.remove(&id) {
                        p.bulk.insert(id);
                    }
                });
                refresh(ui);
            } else if c == last {
                ask(
                    ui,
                    &format!("Unfriend {name}?"),
                    &format!("{name} will be removed from your friends list on VRChat. You'd have to send a new friend request to undo this."),
                    "Unfriend",
                    move |_| send(Command::Unfriend { user_id: id }),
                );
            } else {
                open_payload(ui, Payload::Person { id, name });
            }
        }
        ("moderation", Payload::Moderation { user_id, kind, name }) => {
            ask(ui, &format!("Undo this for {name}?"), "VRChat will stop applying it (for example, they'll be unblocked).", "Undo", move |_| {
                send(Command::Unmoderate { user_id, kind })
            });
        }
        ("notifications", Payload::Notification(id)) => notification_action(ui, &id, c),
        (_, p) => open_payload(ui, p),
    }
}

/// Marks every new notification read (page button and the bell's list).
pub(crate) fn mark_all_notifications_read(ui: &MainWindow) {
    with_state(|st| {
        if let Some(h) = st.history.as_mut() {
            let _ = h.mark_all_notifications_read();
        }
    });
    refresh(ui);
    crate::account_ui::show_notices(ui);
}

/// Does what a notification's column asks: 5 accept, 6 decline, 7 read/unread, 8 delete;
/// other columns open the sender or group. Also used by the bell's list.
pub(crate) fn notification_action(ui: &MainWindow, id: &str, c: i32) {
    let Some(n_) = with_state(|st| st.history.as_ref().and_then(|h| h.notifications(5000).ok()).and_then(|v| v.into_iter().find(|x| x.id == id))).flatten() else { return };
    let set_state = |state: &str| {
        with_state(|st| {
            if let Some(h) = st.history.as_mut() {
                let _ = h.set_notification_state(&n_.id, state);
            }
        });
    };
    if c == 7 {
        if n_.state != "done" {
            set_state(if n_.state == "read" { "new" } else { "read" });
        }
        refresh(ui);
        crate::account_ui::show_notices(ui);
        return;
    }
    let full = as_notification(&n_);
    if full.is_v2() {
        let answer = |t: &str| full.responses().into_iter().find(|(k, _)| k == t);
        match c {
            5 | 6 => {
                let Some((kind, data)) = answer(if c == 5 { "accept" } else { "decline" }) else { return };
                send(Command::RespondNotification { notification_id: n_.id.clone(), response_type: kind, data });
                set_state("done");
            }
            8 => {
                send(Command::DeleteNotification { notification_id: n_.id.clone() });
                set_state("removed");
            }
            3 => {
                if let Some((id, name)) = full.group() {
                    open_payload(ui, Payload::Group { id, name });
                }
                return;
            }
            _ => {
                if !n_.sender_id.is_empty() {
                    open_payload(ui, Payload::Person { id: n_.sender_id.clone(), name: n_.sender.clone() });
                } else if let Some((id, name)) = full.group() {
                    open_payload(ui, Payload::Group { id, name });
                }
                return;
            }
        }
        refresh(ui);
        crate::account_ui::show_notices(ui);
        return;
    }
    match c {
        5 => {
            match n_.kind.as_str() {
                "friendRequest" => send(Command::AcceptFriendRequest { notification_id: n_.id.clone() }),
                "invite" => {
                    if let Some(loc) = n_.details.get("worldId").and_then(|v| v.as_str()) {
                        crate::account_ui::join_location(ui, loc.to_string());
                    }
                    send(Command::HideNotification { notification_id: n_.id.clone() });
                }
                "requestInvite" => {
                    let here = with_state(|st| st.my_location.borrow().clone()).flatten();
                    match here {
                        Some(location) => send(Command::InviteFriend { user_id: n_.sender_id.clone(), location, message_slot: None }),
                        None => {
                            toast(ui, "VRC-LC doesn't know which instance you're in yet.");
                            return;
                        }
                    }
                }
                _ => return,
            }
            set_state("done");
        }
        6 => {
            send(Command::HideNotification { notification_id: n_.id.clone() });
            set_state("done");
        }
        8 => {
            send(Command::HideNotification { notification_id: n_.id.clone() });
            set_state("removed");
        }
        _ => {
            if !n_.sender_id.is_empty() {
                open_payload(ui, Payload::Person { id: n_.sender_id.clone(), name: n_.sender.clone() });
            }
            return;
        }
    }
    refresh(ui);
    crate::account_ui::show_notices(ui);
}

fn connect_social(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let weak = ui.as_weak();
    g.on_bulk_mode_changed(move |on| {
        if !on {
            with_p(|p| p.bulk.clear());
        }
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    // Two steps: review the list, then confirm the count (UI-PAGE-SOCIAL-03).
    let weak = ui.as_weak();
    g.on_bulk_unfriend(move || {
        let Some(ui) = weak.upgrade() else { return };
        let ids: Vec<String> = with_p(|p| p.bulk.iter().cloned().collect());
        if ids.is_empty() {
            return;
        }
        let names: Vec<String> = with_state(|st| ids.iter().map(|id| st.friends.iter().find(|v| v.friend.user.id == *id).map(|v| v.friend.user.display_name.clone()).unwrap_or_else(|| id.clone())).collect()).unwrap_or_default();
        let count = ids.len();
        let list = if names.len() > 40 { format!("{}, and {} more", names[..40].join(", "), names.len() - 40) } else { names.join(", ") };
        ask(&ui, &format!("Step 1 of 2: review {count} friends"), &format!("These friends are selected:\n\n{list}\n\nUntick anyone you want to keep before continuing."), "Continue", move |ui| {
            let ids = ids.clone();
            ask(
                ui,
                &format!("Step 2 of 2: unfriend {count} friends?"),
                "They'll be removed from your friends list on VRChat, one at a time. This can't be undone; you'd have to send new friend requests.",
                &format!("Unfriend {count} friends"),
                move |ui| {
                    with_p(|p| p.bulk.clear());
                    ui.global::<Pages>().set_bulk_mode(false);
                    send(Command::BulkUnfriend { user_ids: ids });
                },
            );
        });
    });
    g.on_load_mutuals(|| {
        let ids: Vec<String> = with_state(|st| st.friends.iter().map(|v| v.friend.user.id.clone()).filter(|id| !st.mutual_counts.contains_key(id)).collect()).unwrap_or_default();
        if !ids.is_empty() {
            send(Command::LoadMutualCounts { user_ids: ids });
        }
    });
    g.on_load_missing(|| {
        let ids: Vec<String> = with_state(|st| {
            let ids: Vec<String> = st
                .friends
                .iter()
                .filter(|v| v.friend.user.date_joined.is_empty() && !st.user_cache.contains_key(&v.friend.user.id))
                .map(|v| v.friend.user.id.clone())
                .collect();
            for id in &ids {
                st.user_cache_requested.insert(id.clone());
            }
            ids
        })
        .unwrap_or_default();
        if !ids.is_empty() {
            send(Command::LoadUserBriefs { user_ids: ids });
        }
    });
}

fn connect_favorites(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let weak = ui.as_weak();
    g.on_fav_group_clicked(move |local, i| {
        with_p(|p| {
            p.fav_group = (local, i.max(0) as usize);
            p.fav_selected.clear();
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_card_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let item = with_p(|p| p.fav_payloads.get(i.max(0) as usize).cloned());
        let Some((thing, payload)) = item else { return };
        if ui.global::<Pages>().get_fav_edit() {
            with_p(|p| {
                if !p.fav_selected.remove(&thing) {
                    p.fav_selected.insert(thing);
                }
            });
            refresh(&ui);
        } else {
            open_payload(&ui, payload);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_edit_changed(move |_| {
        with_p(|p| p.fav_selected.clear());
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_sort_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    g.on_fav_refresh(|| send(Command::LoadFavorites));
    let weak = ui.as_weak();
    g.on_fav_new_group(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let (_, kind_s) = fav_kind(&ui);
        with_state(|st| {
            if let Some(h) = st.history.as_mut() {
                let _ = h.add_local_group(kind_s, &name, Local::now().naive_local());
            }
        });
        refresh(&ui);
    });
    let weak = ui.as_weak();
    g.on_fav_rename_group(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let (kind, kind_s) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        if local {
            with_state(|st| {
                let groups = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
                let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
                if let Some(gr) = groups.get(i.wrapping_sub(offset)).filter(|_| i >= offset) {
                    if let Some(h) = st.history.as_mut() {
                        let _ = h.rename_local_group(gr.id, &name);
                    }
                }
            });
            refresh(&ui);
        } else if let Some(gname) = with_state(|st| fav_groups(&st.favorites, kind).get(i).map(|g| g.name.clone())).flatten() {
            send(Command::UpdateFavoriteGroup { kind, name: gname, display_name: Some(name), visibility: None });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_visibility(move |v| {
        let Some(ui) = weak.upgrade() else { return };
        let (kind, _) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        if local {
            return;
        }
        let vis = ["public", "friends", "private"][v.clamp(0, 2) as usize].to_string();
        if let Some(gname) = with_state(|st| fav_groups(&st.favorites, kind).get(i).map(|g| g.name.clone())).flatten() {
            send(Command::UpdateFavoriteGroup { kind, name: gname, display_name: None, visibility: Some(vis) });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_delete_group(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (kind, kind_s) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
        if !local || i < offset {
            return;
        }
        let target = with_state(|st| st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).and_then(|g| g.get(i - offset).cloned())).flatten();
        if let Some(gr) = target {
            ask(&ui, &format!("Delete \"{}\"?", gr.name), &format!("The local group and its {} entries will be removed from VRC-LC. Nothing changes on VRChat.", gr.count), "Delete", move |ui| {
                with_state(|st| {
                    if let Some(h) = st.history.as_mut() {
                        let _ = h.delete_local_group(gr.id);
                    }
                });
                with_p(|p| p.fav_group = (false, 0));
                refresh(ui);
            });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_move(move |target| {
        let Some(ui) = weak.upgrade() else { return };
        move_selected(&ui, target.max(0) as usize);
    });
    let weak = ui.as_weak();
    g.on_fav_remove_selected(move || {
        let Some(ui) = weak.upgrade() else { return };
        let count = with_p(|p| p.fav_selected.len());
        ask(&ui, &format!("Remove {count} from this group?"), "They'll be taken out of this favorite group.", "Remove", |ui| remove_selected(ui));
    });
}

/// Moves the edit-mode selection to VRChat group `target`, or a local group after them.
fn move_selected(ui: &MainWindow, target: usize) {
    let (kind, kind_s) = fav_kind(ui);
    let (from_local, from_i) = with_p(|p| p.fav_group);
    let selected: Vec<String> = with_p(|p| p.fav_selected.iter().cloned().collect());
    let infos: Vec<(String, String, String, String)> = with_p(|p| {
        p.fav_payloads
            .iter()
            .filter(|(id, _)| selected.contains(id))
            .map(|(id, pl)| {
                let name = match pl {
                    Payload::Person { name, .. } | Payload::World { name, .. } | Payload::Avatar { name, .. } => name.clone(),
                    _ => id.clone(),
                };
                (id.clone(), name, String::new(), String::new())
            })
            .collect()
    });
    with_state(|st| {
        let vr_groups: Vec<String> = fav_groups(&st.favorites, kind).iter().map(|g| g.name.clone()).collect();
        let locals = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
        let picture_of = |id: &str| -> (String, String) {
            match kind {
                FavoriteKind::World => st.favorites.worlds.iter().find(|w| w.id == id).map(|w| (format!("by {}", w.author_name), w.thumbnail_image_url.clone())).unwrap_or_default(),
                FavoriteKind::Avatar => st.favorites.avatars.iter().find(|a| a.id == id).map(|a| (a.author_name.clone(), a.thumbnail_image_url.clone())).unwrap_or_default(),
                FavoriteKind::Friend => st.friends.iter().find(|v| v.friend.user.id == id).map(|v| (v.friend.user.status_description.clone(), v.friend.user.icon_url().to_string())).unwrap_or_default(),
            }
        };
        if target < vr_groups.len() {
            for (id, ..) in &infos {
                send(Command::SetFavoriteGroup { kind, thing_id: id.clone(), group: Some(vr_groups[target].clone()) });
            }
        } else if let Some(gr) = locals.get(target - vr_groups.len()) {
            let now = Local::now().naive_local();
            for (id, name, ..) in &infos {
                let (detail, picture) = picture_of(id);
                if let Some(h) = st.history.as_mut() {
                    let _ = h.add_local_favorite(&LocalFavorite { group_id: gr.id, thing_id: id.clone(), name: name.clone(), detail, picture, added: None }, now);
                }
            }
            // Moving out of a local group removes it there.
            if from_local {
                let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
                if from_i >= offset {
                    if let Some(src) = locals.get(from_i - offset) {
                        if src.id != gr.id {
                            for (id, ..) in &infos {
                                if let Some(h) = st.history.as_mut() {
                                    let _ = h.remove_local_favorite(src.id, id);
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    with_p(|p| p.fav_selected.clear());
    refresh_soon(ui);
}

fn remove_selected(ui: &MainWindow) {
    let (kind, kind_s) = fav_kind(ui);
    let (local, i) = with_p(|p| p.fav_group);
    let selected: Vec<String> = with_p(|p| p.fav_selected.drain().collect());
    if local {
        let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
        if i >= offset {
            with_state(|st| {
                let groups = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
                if let Some(gr) = groups.get(i - offset) {
                    for id in &selected {
                        if let Some(h) = st.history.as_mut() {
                            let _ = h.remove_local_favorite(gr.id, id);
                        }
                    }
                }
            });
        }
    } else {
        for id in selected {
            send(Command::SetFavoriteGroup { kind, thing_id: id, group: None });
        }
    }
    refresh_soon(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_messages_fit_one_table_line() {
        assert_eq!(one_line("Weekly update!\n\nMovie night\tmoved.  "), "Weekly update! Movie night moved.");
    }


    #[test]
    fn column_orders_and_drops() {
        assert_eq!(column_order(&[], 3), [0, 1, 2]);
        assert_eq!(column_order(&[2, 0, 9, 0], 3), [2, 0, 1]);
        // 3 columns of 100, the middle one stretching; table 520 wide → 140 spare.
        let w = [(100.0, false), (100.0, true), (100.0, false)];
        assert_eq!(drop_index(&w, 50.0, 520.0), 0);
        assert_eq!(drop_index(&w, 300.0, 520.0), 1);
        assert_eq!(drop_index(&w, 480.0, 520.0), 2);
        assert_eq!(drop_index(&w, 9999.0, 520.0), 2);
    }

    #[test]
    fn pages_buttons() {
        assert_eq!(page_buttons(1, 5), [1, 2, 3, 4, 5]);
        assert_eq!(page_buttons(1, 25), [1, 2, 3, 0, 25]);
        assert_eq!(page_buttons(12, 25), [1, 0, 10, 11, 12, 13, 14, 0, 25]);
        assert_eq!(page_buttons(25, 25), [1, 0, 23, 24, 25]);
    }

    #[test]
    fn all_turns_others_off() {
        let mut v = vec![true, false, false];
        toggle_types(&mut v, 1);
        assert_eq!(v, [false, true, false]);
        toggle_types(&mut v, 1);
        assert_eq!(v, [true, false, false]);
        toggle_types(&mut v, 2);
        toggle_types(&mut v, 0);
        assert_eq!(v, [true, false, false]);
    }
}
