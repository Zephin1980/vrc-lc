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
use crate::picture_cache::{ICON_PX, PICTURE_PX, THUMB_PX, initial, picture_key};
use crate::{GameLine, GroupCard, Icons, LocationCard, MainWindow, Pages, PictureCard, TableCell, TableColumn, TableRow, TableView, Tile};

const PER_PAGE: [usize; 4] = [10, 20, 50, 100];

mod activity;
mod favorites;
mod groups;
mod my_avatars;
mod notifications;
mod players;
mod search;
mod social;

use activity::*;
use favorites::*;
use groups::*;
pub(crate) use groups::group_tables;
use my_avatars::*;
use notifications::*;
pub(crate) use notifications::{mark_all_notifications_read, notification_action};
use players::*;
use search::*;
use social::*;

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
    /// How many columns the table has.
    columns: usize,
}

impl Default for TState {
    fn default() -> Self {
        Self { sort: 0, asc: false, page: 1, per_page: 20, order: Vec::new(), widths: HashMap::new(), shown: Vec::new(), shown_widths: Vec::new(), columns: 0 }
    }
}

/// Columns added to a table since layouts were saved without a column count: (table,
/// column count now, where the new column went). Old layouts shift over it.
const ADDED_COLUMNS: &[(&str, usize, usize)] = &[("notifications", 10, 4)];

/// Shifts a saved layout over a column added at `at`, so its numbers point at the same columns.
fn make_room(l: &mut vrclc_core::settings::TableLayout, at: usize, count: usize) {
    let shift = |i: usize| if i >= at { i + 1 } else { i };
    l.order = l.order.iter().map(|&i| shift(i)).collect();
    if !l.order.is_empty() {
        // The new column goes where it is in the usual order: before the one now after it.
        let pos = l.order.iter().position(|&i| i == at + 1).unwrap_or(l.order.len());
        l.order.insert(pos, at);
    }
    l.widths = l.widths.iter().filter_map(|(k, v)| Some((shift(k.parse().ok()?).to_string(), *v))).collect();
    if l.sort >= 0 {
        l.sort = shift(l.sort as usize) as i32;
    }
    l.columns = count;
}

/// A table's saved arrangement for its `n` columns, or the defaults. Layouts saved before a
/// column listed in `ADDED_COLUMNS` existed shift over it, so their widths and order still
/// point at the right columns. (Friend List's bulk mode adds a column only while it's on,
/// so a different count alone isn't a reason to drop a layout.)
fn load_table(name: &str, default_sort: i32, n: usize) -> TState {
    let mut saved = with_state(|st| st.settings.lock().unwrap().tables.get(name).cloned()).flatten();
    if let Some(l) = saved.as_mut() {
        if let Some(&(_, count, at)) = ADDED_COLUMNS.iter().find(|(t, count, _)| *t == name && *count == n && l.columns < *count) {
            make_room(l, at, count);
        }
    }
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
                columns: t.columns,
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
    /// Open rows of expandable tables, as "table\u{1}key", and each table's row keys as shown.
    expanded: HashSet<String>,
    expand_keys: HashMap<String, Vec<Option<String>>>,
    /// The group the members and bans tables were last built for.
    group_tables_for: String,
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
    /// Rows that open on click (Feed): a key that stays the same across rebuilds, and what
    /// to show under the row (filled in only while it's open; see `is_open`).
    expand: Option<Expand>,
    payload: Payload,
}

struct Expand {
    key: String,
    more: Option<(String, Option<Image>)>,
}

/// Whether a row of an expandable table is open.
fn is_open(table: &str, key: &str) -> bool {
    with_p(|p| p.expanded.contains(&format!("{table}\u{1}{key}")))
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
        let loaded = load_table(tname, default_sort, cols.len());
        with_p(|p| p.tables.insert(tname.to_string(), loaded));
    }
    let mut st = with_p(|p| p.tables.get(tname).cloned()).unwrap_or_default();
    st.columns = cols.len();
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
    let keys: Vec<Option<String>> = shown.iter().map(|r| r.expand.as_ref().map(|e| e.key.clone())).collect();
    let expandable = keys.iter().any(Option::is_some);
    // The chevron margin of expandable tables.
    let lead = if expandable { 16.0 } else { 0.0 };
    with_p(|p| {
        p.payloads.insert(tname.to_string(), payloads);
        p.expand_keys.insert(tname.to_string(), keys);
    });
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
                    let (extra, picture) = r.expand.and_then(|e| e.more).map_or((None, None), |(t, p)| (Some(t), p));
                    TableRow {
                        cells: ModelRc::new(VecModel::from(cells)),
                        pinned: ModelRc::new(VecModel::from(pins)),
                        dim: r.dim,
                        header: false,
                        collapsed: false,
                        copy: copy.into(),
                        expanded: extra.is_some(),
                        extra: extra.unwrap_or_default().into(),
                        has_extra_picture: picture.is_some(),
                        extra_picture: picture.unwrap_or_default(),
                    }
                })
                .collect::<Vec<_>>(),
        )),
        content_width: order.iter().map(|&i| width_of(i) + 10.0).sum::<f32>() + 20.0 + lead,
        // The part that doesn't shrink: small columns, spacing and padding.
        fixed_width: order.iter().map(|&i| if width_of(i) <= SMALL_COLUMN { width_of(i) + 10.0 } else { 10.0 }).sum::<f32>() + 20.0 + lead,
        sort_column: order.iter().position(|&i| i as i32 == st.sort).map(|p| p as i32).unwrap_or(-1),
        sort_ascending: st.asc,
        page: st.page as i32,
        pages: pages as i32,
        buttons: ModelRc::new(VecModel::from(page_buttons(st.page, pages))),
        per_page_index: PER_PAGE.iter().position(|&x| x == st.per_page).unwrap_or(1) as i32,
        total: total as i32,
        expandable,
    };
    let g = ui.global::<Pages>();
    match tname {
        "feed" => g.set_feed(view),
        "players" => g.set_players(view),
        "friendlog" => g.set_friendlog(view),
        "friendlist" => g.set_friendlist(view),
        "moderation" => g.set_moderation(view),
        "notifications" => g.set_notifications(view),
        "mygroups" => g.set_mygroups(view),
        "gamelog" => g.set_gamelog(view),
        "group-members" => g.set_group_members(view),
        "group-bans" => g.set_group_bans(view),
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
        "groups" => my_groups(ui),
        _ => {}
    }
    // Pages are rebuilt from the history database; note any that get slow as it grows.
    let took = started.elapsed();
    if took > std::time::Duration::from_millis(50) {
        vrclc_core::applog::info(&format!("slow page: {page} took {} ms to rebuild", took.as_millis()));
    }
}

/// Rebuilds the page a table is on: the group tables live in the details view.
fn refresh_table(ui: &MainWindow, table: &str) {
    if table.starts_with("group-") {
        group_tables(ui);
    } else {
        refresh(ui);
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
            refresh_table(&ui, &table);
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
            refresh_table(&ui, &table);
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
                refresh_table(&ui, &table);
            }
        }
    });
    let weak = ui.as_weak();
    g.on_table_go(move |table, page| {
        with_p(|p| p.tables.entry(table.to_string()).or_default().page = page.max(1) as usize);
        if let Some(ui) = weak.upgrade() {
            refresh_table(&ui, &table);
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
            refresh_table(&ui, &table);
        }
    });
    let weak = ui.as_weak();
    g.on_table_row(move |table, row| {
        let Some(ui) = weak.upgrade() else { return };
        // Expandable rows open and close on click; the name cell still opens the person.
        let key = with_p(|p| p.expand_keys.get(table.as_str()).and_then(|k| k.get(row.max(0) as usize).cloned()).flatten());
        if let Some(key) = key {
            with_p(|p| {
                let k = format!("{table}\u{1}{key}");
                if !p.expanded.remove(&k) {
                    p.expanded.insert(k);
                }
            });
            refresh_table(&ui, &table);
            return;
        }
        if table == "notifications" {
            if let Some(Payload::Notification(id)) = payload(&table, row) {
                open_note(&ui, &id);
            }
            return;
        }
        if table == "friendlog" {
            return;
        }
        if table == "group-members" || table == "group-bans" {
            if let Some(Payload::Person { id, name }) = payload(&table, row) {
                open(&ui, Nav::Person { id, name }, true);
            }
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
    g.on_game_view(move |table| {
        let Some(ui) = weak.upgrade() else { return };
        ui.global::<Pages>().set_game_table(table);
        with_state(|st| {
            let mut s = st.settings.lock().unwrap();
            s.window.gamelog_table = table;
            crate::shell_ui::save(&s);
        });
        refresh(&ui);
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
        ("notifications", Payload::Notification(id)) => notification_action(ui, &id, notification_column(c)),
        ("group-members" | "group-bans", Payload::Person { id, name }) => group_cell(ui, table, c, id, name),
        (_, p) => open_payload(ui, p),
    }
}







#[cfg(test)]
mod tests {
    #[test]
    fn old_layouts_make_room_for_a_new_column() {
        let mut l = vrclc_core::settings::TableLayout {
            sort: 4,
            order: vec![1, 0, 4, 2, 3, 5, 6, 7, 8],
            widths: [("4".to_string(), 300.0), ("2".to_string(), 90.0)].into_iter().collect(),
            ..Default::default()
        };
        super::make_room(&mut l, 4, 10);
        assert_eq!(l.sort, 5, "still sorted by Message");
        assert_eq!(l.order, vec![1, 0, 4, 5, 2, 3, 6, 7, 8, 9], "Photo sits just before Message");
        assert_eq!(l.widths.get("5"), Some(&300.0));
        assert_eq!(l.widths.get("2"), Some(&90.0));
        assert_eq!(l.columns, 10);
    }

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
