//! The details views (UI-DET): what's open, the breadcrumb, tabs, the JSON tree, the "…"
//! menu, and building each view (person, world, group, avatar) from what's loaded.

use std::cell::RefCell;
use std::collections::HashSet;

use chrono::{Datelike, Local, NaiveDateTime};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use vrclc_core::account::{Command, GroupDetail, Membership, TabItem, UserTab};
use vrclc_core::api::{Avatar, FavoriteKind, LimitedUser, NewInstanceAccess, REGIONS, World, user_ids_in};
use vrclc_core::friends::Presence;
use vrclc_core::images::PictureRequest;
use vrclc_core::{History, Location};

use crate::account_ui::{
    ProfileSubject, UiState, duration_words, fav_choices, joinable_location, language_name, member_items, open_in_browser, picked_group,
    picked_slot, platform_words, send, set_list, short_date, thousands, toast, with_state,
};
use crate::lists::{ICON_PX, PICTURE_PX, THUMB_PX, initial, picture_key};
use crate::{AvatarView, Chip, Clip, Details, GroupView, InfoPair, InstanceRow, JsonRow, MainWindow, ProfileView, ResultRow, SocialLink, Tile, WorldView};

/// Something the details view can show.
#[derive(Debug, Clone, PartialEq)]
pub enum Nav {
    Person { id: String, name: String },
    World { id: String, name: String },
    Group { id: String, name: String },
    Avatar { id: String, name: String },
}

impl Nav {
    fn id(&self) -> &str {
        match self {
            Nav::Person { id, .. } | Nav::World { id, .. } | Nav::Group { id, .. } | Nav::Avatar { id, .. } => id,
        }
    }
}

// Tab ids (the Slint side uses the same numbers).
const OVERVIEW: i32 = -1;
const INFO: i32 = 0;
const JSON: i32 = 7;
const ACTIVITY: i32 = 6;

#[derive(Default)]
struct DState {
    /// (Debug isn't derived: `pending` holds a closure.)
    /// What's open, oldest first; the last one is shown.
    stack: Vec<Nav>,
    tab: i32,
    /// Unfolded JSON paths ("" is the top level).
    json_open: HashSet<String>,
    /// Activity period: 0 week, 1 month, 2 three months, 3 all time.
    period: i32,
    /// The "…" menu's actions, in order.
    menu: Vec<MenuAction>,
    /// What the confirmation dialog will do.
    pending: Option<Box<dyn FnOnce(&MainWindow)>>,
}

#[derive(Debug, Clone)]
enum MenuAction {
    OpenWebsite(String),
    Invite,
    RequestInvite,
    Unfriend,
}


thread_local! {
    static D: RefCell<DState> = RefCell::new(DState { period: 1, ..Default::default() });
}

fn with_d<R>(f: impl FnOnce(&mut DState) -> R) -> R {
    D.with(|d| f(&mut d.borrow_mut()))
}

fn current() -> Option<Nav> {
    with_d(|d| d.stack.last().cloned())
}

/// Whether the details view is showing this group.
pub(crate) fn is_open_group(group_id: &str) -> bool {
    matches!(current(), Some(Nav::Group { id, .. }) if id == group_id)
}

// ------------------------------------------------------------------ opening

/// Opens something in the details view. `push` keeps the breadcrumb (opened from inside
/// the details); otherwise it starts a new one.
pub fn open(ui: &MainWindow, nav: Nav, push: bool) {
    with_d(|d| {
        if !push {
            d.stack.clear();
        }
        if d.stack.last() != Some(&nav) {
            d.stack.push(nav.clone());
        }
        d.tab = INFO;
        d.json_open = json_open_default();
    });
    load(ui, &nav);
}

/// Pictures in the viewer are fetched at up to this size (longest side).
pub(crate) const VIEW_PX: u32 = 2048;

/// Opens the viewer on the open page's banner (or big picture) or its icon: the copy already
/// on screen straight away, then the full-size one when it arrives.
fn view_picture(ui: &MainWindow, which: &str) {
    let icon = which == "icon";
    // (title, the copy already on screen, url)
    let found = with_state(|st| -> Option<(String, Option<slint::Image>, String)> {
        let cached = |url: &str, size: u32| st.pictures.get(&picture_key(url, size)).cloned();
        if let Some(p) = &st.profile {
            let u = &p.user;
            if icon {
                let url = u.icon_url().to_string();
                return Some((format!("{} · profile picture", u.display_name), cached(&url, ICON_PX), url));
            }
            let url = if u.banner_url.is_empty() { u.picture_url().to_string() } else { u.banner_url.clone() };
            return Some((format!("{} · banner", u.display_name), cached(&url, PICTURE_PX), url));
        }
        if let Some(w) = &st.world {
            let url = if w.image_url.is_empty() { w.thumbnail_image_url.clone() } else { w.image_url.clone() };
            return Some((w.name.clone(), cached(&url, PICTURE_PX).or_else(|| cached(&w.thumbnail_image_url, THUMB_PX)), url));
        }
        if let Some(a) = &st.avatar {
            let url = if a.image_url.is_empty() { a.thumbnail_image_url.clone() } else { a.image_url.clone() };
            return Some((a.name.clone(), cached(&url, PICTURE_PX).or_else(|| cached(&a.thumbnail_image_url, THUMB_PX)), url));
        }
        if let Some(d) = &st.group {
            let g = &d.group;
            let mine = st.my_groups.iter().find(|m| m.group_id == g.id);
            let pick = |own: &str, theirs: Option<&str>| if own.is_empty() { theirs.unwrap_or_default().to_string() } else { own.to_string() };
            if icon {
                let url = pick(&g.icon_url, mine.map(|m| m.icon_url.as_str()));
                return Some((format!("{} · icon", g.name), cached(&url, ICON_PX), url));
            }
            let url = pick(&g.banner_url, mine.map(|m| m.banner_url.as_str()));
            return Some((format!("{} · banner", g.name), cached(&url, PICTURE_PX), url));
        }
        None
    })
    .flatten();
    let Some((title, shown, url)) = found else { return };
    if url.is_empty() {
        return;
    }
    with_state(|st| st.viewer_url = Some(url.clone()));
    let d = ui.global::<Details>();
    d.set_viewer_title(title.into());
    d.set_viewer_has_image(shown.is_some());
    d.set_viewer_image(shown.unwrap_or_default());
    d.set_viewer_loading(true);
    d.set_viewer_open(true);
    send(Command::LoadPictures { requests: vec![PictureRequest { url, size: VIEW_PX }], urgent: true });
}

/// A full-size picture arrived; shown if the viewer still wants it.
pub(crate) fn viewer_picture(ui: &MainWindow, url: &str, pic: Option<&vrclc_core::images::Picture>) {
    if with_state(|st| st.viewer_url.as_deref() == Some(url)) != Some(true) {
        return;
    }
    let d = ui.global::<Details>();
    d.set_viewer_loading(false);
    if let Some(p) = pic {
        d.set_viewer_image(slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&p.rgba, p.width, p.height)));
        d.set_viewer_has_image(true);
    } else if !d.get_viewer_has_image() {
        d.set_viewer_title(format!("{} (couldn't load it)", d.get_viewer_title()).into());
    }
}

fn close_picture(ui: &MainWindow) {
    with_state(|st| st.viewer_url = None);
    let d = ui.global::<Details>();
    d.set_viewer_open(false);
    d.set_viewer_image(Default::default());
    d.set_viewer_has_image(false);
}

/// Shows the given entry (already on the stack) and asks for its details.
fn load(ui: &MainWindow, nav: &Nav) {
    close_picture(ui);
    with_state(|st| {
        st.profile = None;
        st.world = None;
        st.avatar = None;
        st.group = None;
        match nav {
            Nav::Person { id, name } => st.profile = Some(person_subject(st, id, name)),
            Nav::World { id, name } => st.world = Some(world_placeholder(st, id, name)),
            Nav::Avatar { id, .. } => st.avatar = Some(avatar_placeholder(st, id)),
            Nav::Group { id, name } => {
                let mine = st.my_groups.iter().find(|g| g.group_id == *id);
                st.group = Some(GroupDetail {
                    group: vrclc_core::api::Group {
                        id: id.clone(),
                        name: mine.map(|g| g.name.clone()).unwrap_or_else(|| name.clone()),
                        short_code: mine.map(|g| g.short_code.clone()).unwrap_or_default(),
                        discriminator: mine.map(|g| g.discriminator.clone()).unwrap_or_default(),
                        member_count: mine.map(|g| g.member_count).unwrap_or(0),
                        icon_url: mine.map(|g| g.icon_url.clone()).unwrap_or_default(),
                        banner_url: mine.map(|g| g.banner_url.clone()).unwrap_or_default(),
                        ..Default::default()
                    },
                    ..GroupDetail::default()
                });
                st.more_members = false;
            }
        }
    });
    let kind = match nav {
        Nav::Person { .. } => 1,
        Nav::World { .. } => 2,
        Nav::Avatar { .. } => 3,
        Nav::Group { .. } => 4,
    };
    ui.global::<Details>().set_kind(kind);
    refresh(ui);
    match nav {
        Nav::Person { id, .. } => {
            // Your own profile offers your groups to show on it.
            let need_groups = with_state(|st| st.my_groups.is_empty() && st.me.as_ref().is_some_and(|m| m.id == *id)).unwrap_or(false);
            if need_groups {
                send(Command::LoadMyGroups);
            }
            send(Command::LoadUser { user_id: id.clone() });
        }
        Nav::World { id, .. } => send(Command::LoadWorld { world_id: id.clone() }),
        Nav::Group { id, .. } => send(Command::LoadGroup { group_id: id.clone() }),
        Nav::Avatar { id, .. } => {
            // Other people's private avatars can't be looked up; don't ask.
            let ask = with_state(|st| st.my_avatars.iter().any(|a| a.id == *id) || st.avatar.as_ref().is_some_and(|a| a.release_status != "private"))
                .unwrap_or(false);
            if ask {
                send(Command::LoadAvatar { avatar_id: id.clone() });
            }
        }
    }
}

fn person_subject(st: &UiState, id: &str, name: &str) -> ProfileSubject {
    let friend = st.friends.iter().find(|v| v.friend.user.id == id);
    let me = st.me.as_ref().filter(|m| m.id == id);
    let user = friend
        .map(|v| v.friend.user.clone())
        .or_else(|| st.people.iter().find(|u| u.id == id).cloned())
        .or_else(|| {
            me.map(|m| LimitedUser {
                id: m.id.clone(),
                display_name: m.display_name.clone(),
                status: m.status.clone(),
                status_description: m.status_description.clone(),
                bio: m.bio.clone(),
                user_icon: m.user_icon.clone(),
                profile_pic_override: m.profile_pic_override.clone(),
                current_avatar_thumbnail_image_url: m.current_avatar_thumbnail_image_url.clone(),
                ..Default::default()
            })
        })
        .unwrap_or_else(|| LimitedUser { id: id.to_string(), display_name: name.to_string(), ..Default::default() });
    ProfileSubject {
        is_friend: friend.is_some() || user.is_friend,
        presence: friend.map(|v| v.friend.presence.clone()),
        world_name: friend.and_then(|v| v.world_name.clone()),
        user,
    }
}

fn world_placeholder(st: &UiState, id: &str, name: &str) -> World {
    if let Some(w) = st.worlds.iter().find(|w| w.id == id) {
        return World {
            id: w.id.clone(),
            name: w.name.clone(),
            author_name: w.author_name.clone(),
            capacity: w.capacity,
            occupants: w.occupants,
            favorites: w.favorites,
            thumbnail_image_url: w.thumbnail_image_url.clone(),
            release_status: w.release_status.clone(),
            tags: w.tags.clone(),
            ..World::default()
        };
    }
    if let Some(w) = st.favorites.worlds.iter().find(|w| w.id == id) {
        return World {
            id: w.id.clone(),
            name: w.name.clone(),
            author_name: w.author_name.clone(),
            capacity: w.capacity,
            occupants: w.occupants,
            thumbnail_image_url: w.thumbnail_image_url.clone(),
            image_url: w.image_url.clone(),
            ..World::default()
        };
    }
    if let Some(w) = st.world_briefs.get(id) {
        return w.clone();
    }
    World { id: id.to_string(), name: if name.is_empty() { "Loading…".into() } else { name.to_string() }, ..World::default() }
}

fn avatar_placeholder(st: &UiState, id: &str) -> Avatar {
    if let Some(a) = st.my_avatars.iter().find(|a| a.id == id) {
        return a.clone();
    }
    if let Some(a) = st.favorites.avatars.iter().find(|a| a.id == id) {
        return Avatar {
            id: a.id.clone(),
            name: a.name.clone(),
            author_name: a.author_name.clone(),
            thumbnail_image_url: a.thumbnail_image_url.clone(),
            image_url: a.image_url.clone(),
            release_status: a.release_status.clone(),
            ..Avatar::default()
        };
    }
    Avatar { id: id.to_string(), ..Avatar::default() }
}

pub fn close(ui: &MainWindow) {
    with_d(|d| d.stack.clear());
    with_state(|st| {
        st.profile = None;
        st.world = None;
        st.avatar = None;
        st.group = None;
    });
    ui.global::<Details>().set_kind(0);
}

fn back(ui: &MainWindow) {
    let prev = with_d(|d| {
        if d.stack.len() > 1 {
            d.stack.pop();
            d.tab = INFO;
            d.json_open = json_open_default();
        }
        d.stack.last().cloned()
    });
    if let Some(nav) = prev {
        load(ui, &nav);
    }
}

// ------------------------------------------------------------------ callbacks

pub fn connect(ui: &MainWindow) {
    // Right-click Copy anywhere in the app (UI-SHELL-COPY-01).
    let weak = ui.as_weak();
    ui.global::<Clip>().on_copy(move |text| {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_copy_text(text);
        }
    });
    let d = ui.global::<Details>();
    let weak = ui.as_weak();
    d.on_view_picture(move |which| {
        if let Some(ui) = weak.upgrade() {
            view_picture(&ui, &which);
        }
    });
    let weak = ui.as_weak();
    d.on_close_picture(move || {
        if let Some(ui) = weak.upgrade() {
            close_picture(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_close(move || {
        if let Some(ui) = weak.upgrade() {
            close(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_back(move || {
        if let Some(ui) = weak.upgrade() {
            back(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_tab_picked(move |tab| {
        let Some(ui) = weak.upgrade() else { return };
        with_d(|d| d.tab = tab);
        request_tab(tab);
        refresh(&ui);
    });
    let weak = ui.as_weak();
    d.on_period(move |p| {
        with_d(|d| d.period = p);
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    // JSON
    let weak = ui.as_weak();
    d.on_json_toggle(move |path| {
        with_d(|d| {
            let p = path.to_string();
            if !d.json_open.remove(&p) {
                d.json_open.insert(p);
            }
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_json_refresh(move || {
        if let (Some(ui), Some(nav)) = (weak.upgrade(), current()) {
            load(&ui, &nav);
            with_d(|d| d.tab = JSON);
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_json_save(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some(nav) = current() else { return };
        let json = with_state(|st| st.json.get(nav.id()).cloned()).flatten();
        let Some(json) = json else {
            toast(&ui, "Nothing loaded yet to save.");
            return;
        };
        let result = (|| -> std::io::Result<std::path::PathBuf> {
            let dir = vrclc_core::export::export_dir().ok_or_else(|| std::io::Error::other("no Documents folder"))?.join("json");
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(format!("{}.json", nav.id()));
            std::fs::write(&path, serde_json::to_string_pretty(&json).unwrap_or_default())?;
            Ok(path)
        })();
        match result {
            Ok(path) => toast(&ui, &format!("Saved {}", path.display())),
            Err(e) => toast(&ui, &format!("Couldn't save: {e}")),
        }
    });
    // People
    let weak = ui.as_weak();
    d.on_join(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(Some(location)) = with_state(|st| st.profile.as_ref().and_then(joinable_location)) {
            crate::account_ui::join_location(&ui, location);
        }
    });
    let weak = ui.as_weak();
    d.on_invite(move |msg| {
        let Some(ui) = weak.upgrade() else { return };
        invite_them(&ui, msg);
    });
    d.on_request_invite(|msg| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            send(Command::RequestInvite { user_id, message_slot: picked_slot(vrclc_core::api::MessageKind::Request, msg) });
        }
    });
    d.on_add_friend(|| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            send(Command::SendFriendRequest { user_id });
        }
    });
    let weak = ui.as_weak();
    d.on_save_note(move |note| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(nav) = current() else { return };
        let saved = with_state(|st| st.history.as_mut()?.set_note(nav.id(), &note, Local::now().naive_local()).ok()).flatten();
        toast(&ui, if saved.is_some() { "Memo saved." } else { "Couldn't save the memo." });
        refresh(&ui);
    });
    let weak = ui.as_weak();
    d.on_save_world_memo(move |note| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Details>().invoke_save_note(note);
        }
    });
    d.on_save_vrchat_note(|note| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            with_state(|st| {
                if let Some(p) = st.profile.as_mut() {
                    p.user.note = note.to_string();
                }
            });
            send(Command::SetUserNote { user_id, note: note.to_string() });
        }
    });
    d.on_open_link(|i| {
        // Counts the links the page shows, which leaves out empty ones.
        let link = with_state(|st| st.profile.as_ref().and_then(|p| p.user.bio_links.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).nth(i.max(0) as usize).map(str::to_string))).flatten();
        if let Some(link) = link {
            open_in_browser(&link);
        }
    });
    d.on_group_open_link(|i| {
        let link = with_state(|st| st.group.as_ref().and_then(|g| g.group.links.get(i.max(0) as usize).cloned())).flatten();
        if let Some(link) = link {
            open_in_browser(&link);
        }
    });
    d.on_profile_favorite(|i| {
        let cmd = with_state(|st| {
            let p = st.profile.as_ref()?;
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::Friend, thing_id: p.user.id.clone(), group: picked_group(&st.favorites, FavoriteKind::Friend, i) })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    let weak = ui.as_weak();
    d.on_open_current_world(move || {
        let Some(ui) = weak.upgrade() else { return };
        let target = with_state(|st| {
            let p = st.profile.as_ref()?;
            let loc = current_location(st, p)?;
            let l = Location::parse(&loc)?;
            Some((l.world_id, p.world_name.clone().unwrap_or_default()))
        })
        .flatten();
        if let Some((id, name)) = target {
            open(&ui, Nav::World { id, name }, true);
        }
    });
    let weak = ui.as_weak();
    d.on_open_instance_group(move || {
        let Some(ui) = weak.upgrade() else { return };
        let target = with_state(|st| {
            let p = st.profile.as_ref()?;
            let loc = current_location(st, p)?;
            let l = Location::parse(&loc)?;
            let id = l.owner_id.clone().filter(|id| id.starts_with("grp_"))?;
            let name = instance_group(st, &l, st.instance_infos.get(&loc), &mut Vec::new()).unwrap_or_default();
            Some((id, name))
        })
        .flatten();
        if let Some((id, name)) = target {
            open(&ui, Nav::Group { id, name }, true);
        }
    });
    let weak = ui.as_weak();
    d.on_open_represented_group(move || {
        let Some(ui) = weak.upgrade() else { return };
        let target = with_state(|st| {
            let p = st.profile.as_ref()?;
            let g = st.represented.get(&p.user.id)?.as_ref()?;
            Some((g.group_id.clone(), g.name.clone()))
        })
        .flatten();
        if let Some((id, name)) = target {
            open(&ui, Nav::Group { id, name }, true);
        }
    });
    let weak = ui.as_weak();
    d.on_instance_person(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let people = with_state(|st| st.profile.as_ref().map(|p| instance_friends(st, p))).flatten().unwrap_or_default();
        if let Some((id, name)) = people.get(i.max(0) as usize).cloned() {
            open(&ui, Nav::Person { id, name }, true);
        }
    });
    let weak = ui.as_weak();
    d.on_tile_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let tab = with_d(|d| d.tab);
        let item = with_state(|st| {
            let p = st.profile.as_ref()?;
            let items = st.user_tabs.get(&(p.user.id.clone(), tab))?.as_ref().ok()?;
            tab_layout(items, tab).1.get(i.max(0) as usize).cloned().flatten()
        })
        .flatten();
        let Some(item) = item else { return };
        let nav = match tab {
            1 => Nav::Person { id: item.id, name: item.name },
            2 => Nav::Group { id: item.id, name: item.name },
            3 | 4 => Nav::World { id: item.id, name: item.name },
            _ => Nav::Avatar { id: item.id, name: item.name },
        };
        open(&ui, nav, true);
    });
    let weak = ui.as_weak();
    d.on_top_world(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let world = with_state(|st| {
            let since = period_start(with_d(|d| d.period));
            st.history.as_ref()?.most_visited_worlds(since, 10).ok()?.get(i.max(0) as usize).cloned()
        })
        .flatten();
        if let Some((id, name, ..)) = world {
            open(&ui, Nav::World { id, name }, true);
        }
    });
    // Worlds
    let weak = ui.as_weak();
    d.on_join_instance(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(Some(location)) = with_state(|st| st.world_locations.get(i.max(0) as usize).cloned()) {
            crate::account_ui::join_location(&ui, location);
        }
    });
    let weak = ui.as_weak();
    d.on_create_instance(move |access, region| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some(world_id)) = with_state(|st| st.world.as_ref().map(|w| w.id.clone())) else { return };
        let access = NewInstanceAccess::ALL.get(access.max(0) as usize).copied().unwrap_or(NewInstanceAccess::FriendsPlus);
        let region = REGIONS.get(region.max(0) as usize).map(|(code, _)| *code).unwrap_or("us").to_string();
        send(Command::CreateInstance { world_id, access, region });
        toast(&ui, &format!("Starting a new {} instance…", access.label()));
    });
    d.on_world_favorite(|i| {
        let cmd = with_state(|st| {
            let w = st.world.as_ref()?;
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::World, thing_id: w.id.clone(), group: picked_group(&st.favorites, FavoriteKind::World, i) })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    let weak = ui.as_weak();
    d.on_open_author(move || {
        let Some(ui) = weak.upgrade() else { return };
        let author = with_state(|st| {
            if let Some(w) = &st.world {
                return Some((w.author_id.clone(), w.author_name.clone()));
            }
            st.avatar.as_ref().map(|a| (a.author_id.clone(), a.author_name.clone()))
        })
        .flatten();
        if let Some((id, name)) = author.filter(|(id, _)| !id.is_empty()) {
            open(&ui, Nav::Person { id, name }, true);
        }
    });
    let weak = ui.as_weak();
    d.on_refresh_world(move || {
        if let (Some(ui), Some(nav)) = (weak.upgrade(), current()) {
            load(&ui, &nav);
        }
    });
    let weak = ui.as_weak();
    d.on_instance_friend(move |i, k| {
        let Some(ui) = weak.upgrade() else { return };
        let person = with_state(|st| {
            let loc = st.world_locations.get(i.max(0) as usize)?.clone();
            friends_at(st, &loc).get(k.max(0) as usize).cloned()
        })
        .flatten();
        if let Some((id, name)) = person {
            open(&ui, Nav::Person { id, name }, true);
        }
    });
    // Groups
    d.on_group_represent(|on| {
        if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
            send(Command::RepresentGroup { group_id, on });
        }
    });
    let weak = ui.as_weak();
    d.on_group_membership(move |a| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some((group_id, name))) = with_state(|st| st.group.as_ref().map(|g| (g.group.id.clone(), g.group.name.clone()))) else { return };
        match a {
            1 => send(Command::GroupMembership { group_id, action: Membership::Join }),
            3 => send(Command::GroupMembership { group_id, action: Membership::CancelRequest }),
            2 => ask(&ui, "Leave group", &format!("Leave {name}? You may need an invite or approval to get back in."), "Leave", move |_| {
                send(Command::GroupMembership { group_id, action: Membership::Leave });
            }),
            _ => {}
        }
    });
    d.on_group_more_members(|| {
        if let Some(Some((group_id, offset))) = with_state(|st| st.group.as_ref().map(|g| (g.group.id.clone(), g.members.len()))) {
            send(Command::LoadMoreMembers { group_id, offset });
        }
    });
    let weak = ui.as_weak();
    d.on_group_ban(move |text| {
        let Some(ui) = weak.upgrade() else { return };
        let ids = user_ids_in(&text);
        let Some(group_id) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())).flatten() else { return };
        match ids.as_slice() {
            [id] => send(Command::BanFromGroup { group_id, user_id: id.clone() }),
            _ => toast(&ui, "Enter one user ID, like usr_1234abcd-…"),
        }
    });
    d.on_group_unban(|i| {
        let target = with_state(|st| {
            let g = st.group.as_ref()?;
            Some((g.group.id.clone(), g.bans.as_ref()?.get(i.max(0) as usize)?.user_id.clone()))
        })
        .flatten();
        if let Some((group_id, user_id)) = target {
            send(Command::UnbanFromGroup { group_id, user_id });
        }
    });
    d.on_group_import_bans(|text| {
        let ids = user_ids_in(&text);
        if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
            if !ids.is_empty() {
                send(Command::ImportBans { group_id, user_ids: ids });
            }
        }
    });
    d.on_count_ids(|text| user_ids_in(&text).len() as i32);
    let weak = ui.as_weak();
    d.on_group_member(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let m = with_state(|st| st.group.as_ref()?.members.get(i.max(0) as usize).map(|m| (m.user_id.clone(), m.display_name.clone()))).flatten();
        if let Some((id, name)) = m {
            open(&ui, Nav::Person { id, name }, true);
        }
    });
    // Avatars
    d.on_use_avatar(|| {
        if let Some(Some(id)) = with_state(|st| st.avatar.as_ref().map(|a| a.id.clone())) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    d.on_avatar_favorite(|i| {
        let cmd = with_state(|st| {
            let a = st.avatar.as_ref()?;
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::Avatar, thing_id: a.id.clone(), group: picked_group(&st.favorites, FavoriteKind::Avatar, i) })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    // Your own profile
    d.on_own_toggle(|which, on| {
        let (key, value) = match which {
            0 => ("allowAvatarCopying", on),
            1 => ("isBoopingEnabled", on),
            2 => ("hasSharedConnectionsOptOut", !on),
            _ => ("hasDiscordFriendsOptOut", !on),
        };
        send(Command::UpdateProfile { changes: serde_json::json!({ key: value }) });
    });
    let weak = ui.as_weak();
    d.on_own_save(move |pronouns, bio, links, languages| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(me) = with_state(|st| st.me.clone()).flatten() else { return };
        let page = with_state(|st| st.public_profiles.get(&me.id).cloned()).flatten();
        // Pronouns stay on the user record; bio, links and languages are on the profile page.
        let mut user_changes = serde_json::Map::new();
        let current_pronouns = page.as_ref().map(|p| p.pronouns.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| me.pronouns.clone());
        if pronouns.trim() != current_pronouns {
            user_changes.insert("pronouns".into(), pronouns.trim().into());
        }
        let mut page_changes = serde_json::Map::new();
        let Some(page) = page else {
            toast(&ui, "Your profile page hasn't loaded yet; try again in a moment.");
            return;
        };
        if bio.as_str() != page.bio {
            page_changes.insert("bio".into(), bio.as_str().into());
        }
        let links: Vec<String> = links.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        if links != page.bio_links {
            page_changes.insert("bioLinks".into(), links.into());
        }
        let codes: Vec<String> = languages.split([' ', ',']).map(|c| c.trim().to_lowercase()).filter(|c| c.len() == 3 && c.chars().all(|ch| ch.is_ascii_lowercase())).collect();
        if codes != page.language_codes() {
            page_changes.insert("languages".into(), page.languages_for_update(&codes).into());
        }
        if user_changes.is_empty() && page_changes.is_empty() {
            toast(&ui, "Nothing changed.");
            return;
        }
        if !user_changes.is_empty() {
            send(Command::UpdateProfile { changes: serde_json::Value::Object(user_changes) });
        }
        if !page_changes.is_empty() {
            send(Command::UpdatePublicProfile { changes: serde_json::Value::Object(page_changes) });
        }
    });
    d.on_own_represent(|i| {
        let (current, chosen) = with_state(|st| {
            let current = st.my_groups.iter().find(|g| g.is_representing).map(|g| g.group_id.clone());
            let chosen = (i > 0).then(|| st.my_groups.get(i as usize - 1).map(|g| g.group_id.clone())).flatten();
            (current, chosen)
        })
        .unwrap_or_default();
        match (chosen, current) {
            (Some(group_id), current) if current.as_ref() != Some(&group_id) => send(Command::RepresentGroup { group_id, on: true }),
            (None, Some(group_id)) => send(Command::RepresentGroup { group_id, on: false }),
            _ => {}
        }
    });
    let weak = ui.as_weak();
    d.on_own_home_here(move || {
        let Some(ui) = weak.upgrade() else { return };
        let here = with_state(|st| st.my_location.borrow().clone()).flatten().and_then(|l| Location::parse(&l)).map(|l| l.world_id);
        match here {
            Some(world_id) => send(Command::UpdateProfile { changes: serde_json::json!({ "homeLocation": world_id }) }),
            None => toast(&ui, "VRC-LC doesn't know which world you're in yet."),
        }
    });
    // "…" menu and confirmations
    let weak = ui.as_weak();
    d.on_more(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some(nav) = current() else { return };
        let is_friend = with_state(|st| st.profile.as_ref().is_some_and(|p| p.is_friend)).unwrap_or(false);
        let is_me = with_state(|st| st.me.as_ref().is_some_and(|m| m.id == nav.id())).unwrap_or(false);
        let mut actions = Vec::new();
        let site = match &nav {
            Nav::Person { id, .. } => format!("https://vrchat.com/home/user/{id}"),
            Nav::World { id, .. } => format!("https://vrchat.com/home/world/{id}"),
            Nav::Group { id, .. } => format!("https://vrchat.com/home/group/{id}"),
            Nav::Avatar { id, .. } => format!("https://vrchat.com/home/avatar/{id}"),
        };
        actions.push(("Open on vrchat.com".to_string(), MenuAction::OpenWebsite(site)));
        if matches!(nav, Nav::Person { .. }) && is_friend && !is_me {
            actions.push(("Invite to my instance".into(), MenuAction::Invite));
            actions.push(("Request an invite".into(), MenuAction::RequestInvite));
            actions.push(("Unfriend…".into(), MenuAction::Unfriend));
        }
        let names: Vec<SharedString> = actions.iter().map(|(n, _)| n.as_str().into()).collect();
        with_d(|d| d.menu = actions.into_iter().map(|(_, a)| a).collect());
        let g = ui.global::<Details>();
        g.set_menu_items(ModelRc::new(VecModel::from(names)));
        g.set_menu_open(true);
    });
    let weak = ui.as_weak();
    d.on_menu_picked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let action = with_d(|d| d.menu.get(i.max(0) as usize).cloned());
        match action {
            Some(MenuAction::OpenWebsite(url)) => open_in_browser(&url),
            Some(MenuAction::Invite) => invite_them(&ui, 0),
            Some(MenuAction::RequestInvite) => ui.global::<Details>().invoke_request_invite(0),
            Some(MenuAction::Unfriend) => {
                let who = with_state(|st| st.profile.as_ref().map(|p| (p.user.id.clone(), p.user.display_name.clone()))).flatten();
                if let Some((user_id, name)) = who {
                    ask(
                        &ui,
                        &format!("Unfriend {name}?"),
                        &format!("{name} will be removed from your friends list on VRChat. You'd have to send a new friend request to undo this."),
                        "Unfriend",
                        move |_| send(Command::Unfriend { user_id }),
                    );
                }
            }
            None => {}
        }
    });
    let weak = ui.as_weak();
    d.on_confirmed(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.global::<Details>().set_confirm_title(SharedString::new());
        if let Some(action) = with_d(|d| d.pending.take()) {
            action(&ui);
        }
    });
}

/// Asks before doing something that can't be undone; `action` runs on confirm.
pub fn ask(ui: &MainWindow, title: &str, message: &str, button: &str, action: impl FnOnce(&MainWindow) + 'static) {
    with_d(|d| d.pending = Some(Box::new(action)));
    let g = ui.global::<Details>();
    g.set_confirm_message(message.into());
    g.set_confirm_button(button.into());
    g.set_confirm_title(title.into());
}

fn invite_them(ui: &MainWindow, msg: i32) {
    let target = with_state(|st| (st.profile.as_ref().map(|p| p.user.id.clone()), st.my_location.borrow().clone())).unwrap_or_default();
    match target {
        (Some(user_id), Some(location)) => {
            send(Command::InviteFriend { user_id, location, message_slot: picked_slot(vrclc_core::api::MessageKind::Invite, msg) })
        }
        (Some(_), None) => toast(ui, "VRC-LC doesn't know which instance you're in yet. It reads that from VRChat's log once you join one."),
        _ => {}
    }
}

/// Asks for a person tab's data if it isn't loaded.
fn request_tab(tab: i32) {
    let Some(Nav::Person { id, .. }) = current() else { return };
    let kind = match tab {
        1 => UserTab::MutualFriends,
        2 => UserTab::Groups,
        3 => UserTab::Worlds,
        4 => UserTab::FavoriteWorlds,
        5 => UserTab::Avatars,
        _ => return,
    };
    let loaded = with_state(|st| st.user_tabs.contains_key(&(id.clone(), tab))).unwrap_or(true);
    // Someone else's favorite worlds: VRChat only shows their public favorite groups, which
    // come with the profile page.
    let is_me = with_state(|st| st.me.as_ref().is_some_and(|m| m.id == id)).unwrap_or(false);
    if tab == 4 && !is_me {
        with_state(|st| {
            let items = st
                .public_profiles
                .get(&id)
                .map(|p| {
                    p.world_favorite_lists
                        .iter()
                        .map(|l| vrclc_core::account::TabItem {
                            id: l.id.clone(),
                            name: l.name.clone(),
                            detail: format!("{} worlds · public favorite group", l.count),
                            picture_url: l.thumbnails.first().cloned().unwrap_or_default(),
                            ..Default::default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            st.user_tabs.insert((id.clone(), tab), Ok(items));
        });
        return;
    }
    if !loaded {
        send(Command::LoadUserTab { user_id: id, tab: kind });
    }
}

pub fn tab_number(tab: UserTab) -> i32 {
    match tab {
        UserTab::MutualFriends => 1,
        UserTab::Groups => 2,
        UserTab::Worlds => 3,
        UserTab::FavoriteWorlds => 4,
        UserTab::Avatars => 5,
    }
}

// ------------------------------------------------------------------ building the views

/// Redraws the open details view from what's loaded.
pub fn refresh(ui: &MainWindow) {
    let Some(nav) = current() else {
        ui.global::<Details>().set_kind(0);
        return;
    };
    let g = ui.global::<Details>();
    // Copy the trail first: crumb_name looks at other state and mustn't run while D is held.
    let stack = with_d(|d| d.stack.clone());
    let crumbs: Vec<SharedString> = stack.iter().enumerate().map(|(i, n)| crumb_name(n, i + 1 == stack.len()).into()).collect();
    g.set_crumbs(ModelRc::new(VecModel::from(crumbs)));
    let (names, ids) = tabs_for(&nav);
    let tab = with_d(|d| {
        if !ids.contains(&d.tab) {
            d.tab = INFO;
        }
        d.tab
    });
    g.set_tab_names(ModelRc::new(VecModel::from(names.into_iter().map(SharedString::from).collect::<Vec<_>>())));
    g.set_tab_ids(ModelRc::new(VecModel::from(ids)));
    g.set_tab(tab);
    let invites = ui.get_invite_message_options();
    g.set_invite_messages(invites);
    g.set_request_messages(ui.get_request_message_options());
    let mut wanted = Vec::new();
    match nav {
        Nav::Person { .. } => {
            let view = with_state(|st| person_view(st, tab, &mut wanted)).unwrap_or_default();
            g.set_profile(view);
        }
        Nav::World { .. } => {
            let view = with_state(|st| world_view(st, &mut wanted)).unwrap_or_default();
            g.set_world(view);
        }
        Nav::Group { .. } => {
            // The member lists go through set_list, which needs the state itself, so they
            // are filled in after the state is let go.
            if let Some((mut view, members, bans)) = with_state(|st| group_view(st, &mut wanted)) {
                view.members = set_list("group-members", members);
                view.bans = set_list("group-bans", bans);
                g.set_group(view);
                crate::group_admin_ui::refresh(ui);
            } else {
                g.set_group(GroupView::default());
            }
        }
        Nav::Avatar { .. } => {
            let view = with_state(|st| avatar_view(st, &mut wanted)).unwrap_or_default();
            g.set_avatar(view);
        }
    }
    let (pictures, commands): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|w| matches!(w, Want::Picture(_)));
    let pictures: Vec<PictureRequest> = pictures.into_iter().filter_map(|w| if let Want::Picture(p) = w { Some(p) } else { None }).collect();
    if !pictures.is_empty() {
        send(Command::LoadPictures { requests: pictures, urgent: true });
    }
    for c in commands {
        if let Want::Command(c) = c {
            send(c);
        }
    }
}

thread_local! {
    static REFRESH_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Redraws soon, once, however many times it's asked in the meantime (pictures arrive in
/// bursts).
pub fn refresh_soon(ui: &MainWindow) {
    if REFRESH_PENDING.with(|p| p.replace(true)) {
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(120), move || {
        REFRESH_PENDING.with(|p| p.set(false));
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
}

/// Things a view still needs.
enum Want {
    Picture(PictureRequest),
    Command(Command),
}

fn crumb_name(n: &Nav, is_last: bool) -> String {
    let name = match n {
        Nav::Person { name, .. } | Nav::World { name, .. } | Nav::Group { name, .. } | Nav::Avatar { name, .. } => name.clone(),
    };
    let loaded = with_state(|st| match n {
        Nav::Person { .. } => st.profile.as_ref().map(|p| p.user.display_name.clone()),
        Nav::World { .. } => st.world.as_ref().map(|w| w.name.clone()),
        Nav::Group { .. } => st.group.as_ref().map(|g| g.group.name.clone()),
        Nav::Avatar { .. } => st.avatar.as_ref().map(|a| a.name.clone()),
    })
    .flatten()
    .filter(|s| !s.is_empty());
    match (is_last, loaded) {
        (true, Some(l)) => l,
        _ if !name.is_empty() => name,
        _ => match n {
            Nav::Person { .. } => "Person",
            Nav::World { .. } => "World",
            Nav::Group { .. } => "Group",
            Nav::Avatar { .. } => "Avatar",
        }
        .to_string(),
    }
}

fn tabs_for(nav: &Nav) -> (Vec<&'static str>, Vec<i32>) {
    match nav {
        Nav::Person { id, .. } => {
            let me = with_state(|st| st.me.as_ref().is_some_and(|m| m.id == *id)).unwrap_or(false);
            if me {
                (vec!["Profile", "Info", "Groups", "Worlds", "Favorite Worlds", "Avatars", "Activity", "JSON"], vec![OVERVIEW, 0, 2, 3, 4, 5, 6, 7])
            } else {
                // VRChat doesn't show other people's avatars or private favorites, so those
                // tabs appear only when there's something public (item 3).
                let public_favs = with_state(|st| st.public_profiles.get(id).is_some_and(|p| !p.world_favorite_lists.is_empty())).unwrap_or(false);
                let mut names = vec!["Profile", "Info", "Mutual Friends", "Groups", "Worlds"];
                let mut ids = vec![OVERVIEW, 0, 1, 2, 3];
                if public_favs {
                    names.push("Favorite Worlds");
                    ids.push(4);
                }
                names.extend(["Activity", "JSON"]);
                ids.extend([6, 7]);
                (names, ids)
            }
        }
        Nav::World { .. } => (vec!["World", "Instances", "JSON"], vec![OVERVIEW, 0, 7]),
        Nav::Avatar { .. } => (vec!["Avatar", "Info", "JSON"], vec![OVERVIEW, 0, 7]),
        Nav::Group { .. } => {
            let moderate = with_state(|st| st.group.as_ref().is_some_and(|g| g.bans.is_some())).unwrap_or(false);
            let manage = with_state(|st| crate::group_admin_ui::can_manage(st)).unwrap_or(false);
            let mut names = vec!["Group", "Info", "Posts", "Events", "Members", "Photos"];
            let mut ids = vec![OVERVIEW, 0, 1, 8, 2, 3];
            if moderate {
                names.push("Moderation");
                ids.push(4);
            }
            if manage {
                names.push("Manage");
                ids.push(9);
            }
            names.push("JSON");
            ids.push(7);
            (names, ids)
        }
    }
}

fn picture(st: &UiState, url: &str, size: u32, wanted: &mut Vec<Want>) -> Option<slint::Image> {
    if url.is_empty() {
        return None;
    }
    let img = st.pictures.get(&picture_key(url, size)).cloned();
    if img.is_none() {
        wanted.push(Want::Picture(PictureRequest { url: url.to_string(), size }));
    }
    img
}

fn pair(label: &str, value: impl Into<String>) -> InfoPair {
    InfoPair { label: label.into(), value: value.into().into() }
}

/// A chip coloured like plain text in either theme.
const NEUTRAL: slint::Color = slint::Color::from_argb_u8(0, 0, 0, 0);

fn chip(text: impl Into<String>, color: slint::Color, icon: i32) -> Chip {
    Chip { text: text.into().into(), color, icon }
}

fn rgb(hex: u32) -> slint::Color {
    slint::Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn rank_color(rank: &str) -> slint::Color {
    match rank {
        "Trusted User" => rgb(0xa78bfa),
        "Known User" => rgb(0xf97316),
        "User" => rgb(0x22c55e),
        "New User" => rgb(0x3b82f6),
        _ => rgb(0xa1a1aa),
    }
}

/// "3 hours, 55 mins", "1 year, 9 months": the two largest units.
fn ago(from: NaiveDateTime) -> String {
    let now = Local::now().naive_local();
    let mins = (now - from).num_minutes().max(0);
    span(mins)
}

fn span(mins: i64) -> String {
    let (y, mo, d, h, m) = (mins / 525_600, mins / 43_200 % 12, mins / 1440 % 30, mins / 60 % 24, mins % 60);
    let unit = |n: i64, s: &str| format!("{n} {s}{}", if n == 1 { "" } else { "s" });
    if y > 0 {
        if mo > 0 { format!("{}, {}", unit(y, "year"), unit(mo, "month")) } else { unit(y, "year") }
    } else if mins >= 43_200 {
        if d > 0 { format!("{}, {}", unit(mins / 43_200, "month"), unit(d, "day")) } else { unit(mins / 43_200, "month") }
    } else if mins >= 1440 {
        if h > 0 { format!("{}, {}", unit(mins / 1440, "day"), unit(h, "hour")) } else { unit(mins / 1440, "day") }
    } else if mins >= 60 {
        if m > 0 { format!("{}, {}", unit(mins / 60, "hour"), unit(m, "min")) } else { unit(mins / 60, "hour") }
    } else {
        unit(mins, "min")
    }
}

fn iso_ago(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| ago(t.with_timezone(&Local).naive_local())).unwrap_or_default()
}

fn date_ago(date: &str) -> String {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)).map(ago).unwrap_or_default()
}

fn period_start(period: i32) -> NaiveDateTime {
    let days = match period {
        0 => 7,
        1 => 30,
        2 => 90,
        _ => return NaiveDateTime::MIN,
    };
    Local::now().naive_local() - chrono::Duration::days(days)
}

fn current_location(st: &UiState, p: &ProfileSubject) -> Option<String> {
    if st.me.as_ref().is_some_and(|m| m.id == p.user.id) {
        return st.my_location.borrow().clone();
    }
    match &p.presence {
        Some(Presence::InGame { location }) if location.starts_with("wrld_") => Some(location.clone()),
        _ => None,
    }
}

/// Friends in the same instance as the person shown (them excluded).
fn instance_friends(st: &UiState, p: &ProfileSubject) -> Vec<(String, String)> {
    let Some(loc) = current_location(st, p) else { return Vec::new() };
    let mut v = friends_at(st, &loc);
    v.retain(|(id, _)| *id != p.user.id);
    v
}

thread_local! {
    /// Group IDs whose names were asked for, so each is looked up once.
    static GROUP_NAMES_ASKED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// The name of the group a group instance belongs to: from the instance record when VRChat
/// includes it, then your own groups, then a lookup of the `grp_…` in the location.
fn instance_group(st: &UiState, l: &Location, info: Option<&vrclc_core::api::InstanceInfo>, wanted: &mut Vec<Want>) -> Option<String> {
    if let Some(name) = info.map(|i| i.group_name.clone()).filter(|n| !n.is_empty()) {
        return Some(name);
    }
    let id = l.owner_id.as_deref().filter(|id| id.starts_with("grp_"))?;
    if let Some(g) = st.my_groups.iter().find(|g| g.group_id == id) {
        return Some(g.name.clone());
    }
    if let Some(known) = st.group_names.get(id) {
        return known.clone();
    }
    if GROUP_NAMES_ASKED.with(|a| a.borrow_mut().insert(id.to_string())) {
        wanted.push(Want::Command(Command::LoadGroupName { group_id: id.to_string() }));
    }
    None
}

fn friends_at(st: &UiState, location: &str) -> Vec<(String, String)> {
    st.friends
        .iter()
        .filter(|v| matches!(&v.friend.presence, Presence::InGame { location: l } if l == location))
        .map(|v| (v.friend.user.id.clone(), v.friend.user.display_name.clone()))
        .collect()
}

fn person_tiles(st: &UiState, people: &[(String, String)], wanted: &mut Vec<Want>) -> (Vec<Tile>, i32) {
    let tiles: Vec<Tile> = people
        .iter()
        .enumerate()
        .map(|(i, (id, name))| {
            let f = st.friends.iter().find(|v| v.friend.user.id == *id);
            let pic = f.and_then(|v| picture(st, v.friend.user.icon_url(), ICON_PX, wanted));
            Tile {
                title: name.as_str().into(),
                detail: f.map(|v| v.friend.user.status_description.clone()).unwrap_or_default().into(),
                has_picture: pic.is_some(),
                picture: pic.unwrap_or_default(),
                round: true,
                status: f.map(|v| v.friend.user.status.clone()).unwrap_or_default().into(),
                initial: initial(name),
                col: (i % 3) as i32,
                row: (i / 3) as i32,
                ..Default::default()
            }
        })
        .collect();
    let rows = people.len().div_ceil(3) as i32;
    (tiles, rows)
}

/// Tiles for a person tab: sections become headers. Returns (tiles, item per tile, rows).
fn tab_layout(items: &[TabItem], tab: i32) -> (Vec<(Tile, String)>, Vec<Option<TabItem>>, i32) {
    let mut sections: Vec<(String, Vec<&TabItem>)> = Vec::new();
    for it in items {
        let key = match tab {
            2 => if it.section == "own" { "Own Groups".to_string() } else { "Groups".to_string() },
            4 => if it.section.is_empty() { "Favorites".to_string() } else { it.section.clone() },
            _ => String::new(),
        };
        match sections.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(it),
            None => sections.push((key, vec![it])),
        }
    }
    if tab == 2 {
        sections.sort_by_key(|(k, _)| *k != "Own Groups");
    }
    let mut out = Vec::new();
    let mut targets = Vec::new();
    let mut row = 0;
    for (key, list) in sections {
        if !key.is_empty() {
            out.push((Tile { header: true, title: format!("{key} ({})", list.len()).into(), row, ..Default::default() }, String::new()));
            targets.push(None);
            row += 1;
        }
        for (i, it) in list.iter().enumerate() {
            let t = Tile {
                title: it.name.as_str().into(),
                detail: it.detail.as_str().into(),
                round: matches!(tab, 1 | 2),
                status: it.status.as_str().into(),
                initial: initial(&it.name),
                col: (i % 3) as i32,
                row: row + (i / 3) as i32,
                ..Default::default()
            };
            out.push((t, it.picture_url.clone()));
            targets.push(Some((*it).clone()));
        }
        row += list.len().div_ceil(3) as i32;
    }
    (out, targets, row)
}

fn grid_values(grid: &[[u32; 24]; 7]) -> (Vec<i32>, u32) {
    let max = grid.iter().flatten().copied().max().unwrap_or(0);
    (grid.iter().flatten().map(|&m| if max == 0 { 0 } else { (m as u64 * 100 / max as u64) as i32 }).collect(), max)
}

const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// "Most active day: Saturday · Peak hours: 21:00–01:00".
fn activity_words(grid: &[[u32; 24]; 7]) -> String {
    let day_totals: Vec<u32> = grid.iter().map(|d| d.iter().sum()).collect();
    if day_totals.iter().all(|&t| t == 0) {
        return "No activity seen in this period yet (VRC-LC only sees what happens while it runs).".into();
    }
    let best_day = (0..7).max_by_key(|&d| day_totals[d]).unwrap_or(0);
    let hours: Vec<u32> = (0..24).map(|h| grid.iter().map(|d| d[h]).sum()).collect();
    // The best 4-hour window.
    let start = (0..24).max_by_key(|&h| (0..4).map(|k| hours[(h + k) % 24]).sum::<u32>()).unwrap_or(0);
    format!("Most active day: {} · Peak hours: {:02}:00–{:02}:00", DAYS[best_day], start, (start + 4) % 24)
}

fn person_view(st: &UiState, tab: i32, wanted: &mut Vec<Want>) -> ProfileView {
    let Some(p) = &st.profile else { return ProfileView::default() };
    let u = &p.user;
    let is_me = st.me.as_ref().is_some_and(|m| m.id == u.id);
    let in_game = matches!(p.presence, Some(Presence::InGame { .. }));
    let (status, status_label) = match &p.presence {
        Some(Presence::Offline) => ("offline".to_string(), "Offline"),
        _ => (u.status.clone(), vrclc_core::api::Status::from_api(&u.status).map(vrclc_core::api::Status::label).unwrap_or("Offline")),
    };
    // Banner: their VRChat+ banner, else their big picture.
    let banner_url = if u.banner_url.is_empty() { u.picture_url().to_string() } else { u.banner_url.clone() };
    let banner = picture(st, &banner_url, PICTURE_PX, wanted);
    let icon = picture(st, u.icon_url(), ICON_PX, wanted);
    let mut chips = vec![chip(u.trust_rank(), rank_color(u.trust_rank()), 6)];
    if u.age_verification_status == "18+" {
        chips.push(chip("18+", rgb(0x60a5fa), 3));
    }
    match u.last_platform.as_str() {
        "standalonewindows" => chips.push(chip("PC", rgb(0x60a5fa), 1)),
        "android" => chips.push(chip("Android", rgb(0x4ade80), 2)),
        "ios" => chips.push(chip("iOS", NEUTRAL, 2)),
        _ => {}
    }
    let languages: Vec<SharedString> = u.languages().into_iter().map(|c| format!("{} ({c})", language_name(c)).into()).collect();
    let badges: Vec<slint::Image> = u.badges.iter().filter_map(|b| picture(st, &b.badge_image_url, THUMB_PX, wanted)).collect();
    // Avatar info
    let (avatar_name, avatar_detail) = if is_me {
        let current = st.me.as_ref().map(|m| m.current_avatar.clone()).unwrap_or_default();
        match st.my_avatars.iter().find(|a| a.id == current) {
            Some(a) => (a.name.clone(), if a.release_status == "public" { "Public".to_string() } else { "Private".to_string() }),
            None => ("—".to_string(), String::new()),
        }
    } else {
        ("—".to_string(), "VRChat doesn't say which avatar others wear".to_string())
    };
    let avatar_picture = picture(st, &u.current_avatar_thumbnail_image_url, THUMB_PX, wanted);
    // Represented group
    let group = st.represented.get(&u.id).cloned().flatten();
    let group_icon = group.as_ref().and_then(|g| picture(st, &g.icon_url, ICON_PX, wanted));
    let group_banner = group.as_ref().and_then(|g| picture(st, &g.banner_url, PICTURE_PX, wanted));
    // Current instance
    let loc = current_location(st, p);
    let parsed = loc.as_deref().and_then(Location::parse);
    let (mut inst_world, mut inst_thumb, mut inst_capacity) = (p.world_name.clone().unwrap_or_default(), String::new(), 0);
    if let Some(l) = &parsed {
        match st.world_briefs.get(&l.world_id) {
            Some(w) => {
                if inst_world.is_empty() {
                    inst_world = w.name.clone();
                }
                inst_thumb = w.thumbnail_image_url.clone();
                inst_capacity = w.capacity;
            }
            None => wanted.push(Want::Command(Command::LoadWorldBrief { world_id: l.world_id.clone() })),
        }
        if let Some(loc) = &loc {
            if !st.instance_infos.contains_key(loc) {
                wanted.push(Want::Command(Command::LoadInstanceInfo { location: loc.clone() }));
            }
        }
    }
    let inst_info = loc.as_ref().and_then(|l| st.instance_infos.get(l));
    let inst_access = parsed
        .as_ref()
        .map(|l| {
            let region = l.region.as_deref().map(|r| format!("{} · ", r.to_uppercase())).unwrap_or_default();
            format!("{region}{} · #{}", l.access, l.instance_name)
        })
        .unwrap_or_default();
    let inst_group = parsed.as_ref().and_then(|l| instance_group(st, l, inst_info, wanted)).unwrap_or_default();
    let friends_here = if p.presence.is_some() || is_me { instance_friends(st, p) } else { Vec::new() };
    let inst_players = match inst_info {
        Some(i) => format!("{}/{} · {} friend{}", i.user_count, i.capacity.max(inst_capacity), friends_here.len(), if friends_here.len() == 1 { "" } else { "s" }),
        None if !friends_here.is_empty() => format!("{} friend{} here", friends_here.len(), if friends_here.len() == 1 { "" } else { "s" }),
        None => String::new(),
    };
    let (inst_people, inst_rows) = person_tiles(st, &friends_here, wanted);
    let inst_picture = picture(st, &inst_thumb, THUMB_PX, wanted);
    // Stats
    let h = st.history.as_ref();
    let mut stats = Vec::new();
    if !is_me {
        if let Some((t, online)) = h.and_then(|h| h.last_presence_change(&u.id).ok().flatten()) {
            stats.push(pair(if online { "Online for" } else { "Offline for" }, ago(t)));
        }
        let (met, last) = h.and_then(|h| h.times_met(&u.id).ok()).unwrap_or((0, None));
        stats.push(pair("Last seen with you", last.map(ago).map(|a| format!("{a} ago")).unwrap_or_default()));
        stats.push(pair("Friended", h.and_then(|h| h.friended_at(&u.id).ok().flatten()).map(|t| format!("{} ago", ago(t))).unwrap_or_default()));
        stats.push(pair("Time together", h.and_then(|h| h.minutes_together(&u.id).ok()).filter(|m| *m > 0).map(duration_words).unwrap_or_default()));
        stats.push(pair("Join count", if met > 0 { met.to_string() } else { String::new() }));
    } else {
        let played: f32 = h.and_then(|h| h.daily_playtime(3650).ok()).map(|d| d.iter().map(|x| x.1).sum()).unwrap_or(0.0);
        stats.push(pair("Play time", span((played * 60.0) as i64)));
        if let Some(rec) = h.and_then(|h| h.recent_instances(1).ok()).and_then(|v| v.into_iter().next()) {
            stats.push(pair("Last in VRChat", format!("{} ago", ago(rec.joined_at))));
        }
    }
    let mut info = vec![
        pair("Last activity", iso_ago(&u.last_activity).to_string() + if u.last_activity.is_empty() { "" } else { " ago" }),
        pair("Date joined", date_ago(&u.date_joined)),
        pair("Avatar cloning", if u.allow_avatar_copying { "Enabled" } else { "Disabled" }),
    ];
    if let Some(platform) = platform_words(&u.last_platform) {
        info.push(pair("Plays on", platform));
    }
    let own = if is_me {
        let me = st.me.as_ref().expect("is_me");
        vec![pair("Avatar cloning", if me.allow_avatar_copying { "Enabled" } else { "Disabled" })]
    } else {
        Vec::new()
    };
    // The open grid tab
    let (mut tab_tiles, mut tab_rows, mut tab_message, mut tab_total) = (Vec::new(), 0, String::new(), String::new());
    if (1..=5).contains(&tab) {
        match st.user_tabs.get(&(u.id.clone(), tab)) {
            None => tab_message = "Loading…".into(),
            Some(Err(e)) => tab_message = format!("VRChat didn't share this: {e}"),
            Some(Ok(items)) => {
                let (tiles, _, rows) = tab_layout(items, tab);
                tab_total = format!("Total {}", items.len());
                if items.is_empty() {
                    tab_message = "Nothing here.".into();
                }
                tab_rows = rows;
                tab_tiles = tiles
                    .into_iter()
                    .map(|(mut t, url)| {
                        let size = if t.round { ICON_PX } else { THUMB_PX };
                        if let Some(img) = picture(st, &url, size, wanted) {
                            t.picture = img;
                            t.has_picture = true;
                        }
                        t
                    })
                    .collect();
            }
        }
    }
    // Activity
    let period = with_d(|d| d.period);
    let since = period_start(period);
    let grid = if is_me { h.and_then(|h| h.my_activity(since).ok()) } else { h.and_then(|h| h.activity_since(&u.id, since).ok()) }.unwrap_or([[0; 24]; 7]);
    let (heat, _) = grid_values(&grid);
    let active_text = activity_words(&grid);
    let (mut overlap, mut overlap_text, mut overlap_pct, mut has_overlap) = (Vec::new(), String::new(), 0.0f32, false);
    if !is_me && tab == ACTIVITY {
        let mine = h.and_then(|h| h.my_activity(since).ok()).unwrap_or([[0; 24]; 7]);
        let mut both = [[0u32; 24]; 7];
        for d in 0..7 {
            for hr in 0..24 {
                both[d][hr] = grid[d][hr].min(mine[d][hr]);
            }
        }
        let theirs: u32 = grid.iter().flatten().sum();
        let shared: u32 = both.iter().flatten().sum();
        has_overlap = theirs > 0;
        overlap_pct = if theirs > 0 { shared as f32 / theirs as f32 } else { 0.0 };
        overlap = grid_values(&both).0;
        overlap_text = if shared > 0 {
            let (d, hr) = (0..7).flat_map(|d| (0..24).map(move |h| (d, h))).max_by_key(|&(d, h)| both[d][h]).unwrap_or((0, 0));
            format!("Peak overlap: {}, {:02}:00–{:02}:00", DAYS[d], hr, (hr + 1) % 24)
        } else {
            "You haven't been online at the same times yet.".into()
        };
    }
    let (mut daily, mut daily_labels, mut daily_avg, mut top_worlds, mut top_rows) = (Vec::new(), Vec::new(), String::new(), Vec::new(), 0);
    if is_me && tab == ACTIVITY {
        let days = match period {
            0 => 7,
            1 => 30,
            2 => 90,
            _ => 90,
        };
        let d = h.and_then(|h| h.daily_playtime(days).ok()).unwrap_or_default();
        let total: f32 = d.iter().map(|x| x.1).sum();
        daily_avg = format!("Daily average: {:.1} h", total / d.len().max(1) as f32);
        let step = (d.len() / 6).max(1);
        daily_labels = d.iter().enumerate().map(|(i, (day, _))| if i % step == 0 { format!("{}/{}", day.month(), day.day()).into() } else { SharedString::new() }).collect();
        daily = d.into_iter().map(|x| x.1).collect();
        let worlds = h.and_then(|h| h.most_visited_worlds(since, 10).ok()).unwrap_or_default();
        top_rows = worlds.len().div_ceil(3) as i32;
        top_worlds = worlds
            .iter()
            .enumerate()
            .map(|(i, (id, name, visits, minutes))| {
                let thumb = st.world_briefs.get(id).map(|b| b.thumbnail_image_url.clone()).unwrap_or_default();
                let pic = picture(st, &thumb, THUMB_PX, wanted);
                Tile {
                    title: format!("#{} {}", i + 1, if name.is_empty() { id.as_str() } else { name.as_str() }).into(),
                    detail: format!("{visits} visit{} · {}", if *visits == 1 { "" } else { "s" }, duration_words(*minutes)).into(),
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    col: (i % 3) as i32,
                    row: (i / 3) as i32,
                    ..Default::default()
                }
            })
            .collect();
    }
    let peak = if heat.iter().any(|&v| v > 0) { "From the times VRC-LC was running.".to_string() } else { String::new() };
    let current = st.favorites.friends.iter().find(|f| f.favorite_id == u.id).and_then(|f| f.tags.first()).map(String::as_str);
    let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::Friend, current);
    let links: Vec<SharedString> = u.bio_links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
    let my_note = st.history.as_ref().and_then(|h| h.note(&u.id).ok().flatten()).unwrap_or_default();
    let json = if tab == JSON { json_rows(st.json.get(&u.id)) } else { Vec::new() };
    ProfileView {
        open: true,
        name: u.display_name.clone().into(),
        status: status.into(),
        status_label: status_label.into(),
        status_note: u.status_description.clone().into(),
        trust: u.trust_rank().into(),
        bio: u.bio.clone().into(),
        my_note: my_note.into(),
        is_friend: p.is_friend,
        can_join: joinable_location(p).is_some(),
        can_invite: p.is_friend && st.my_location.borrow().is_some(),
        can_request: p.is_friend && in_game,
        heat: ModelRc::new(VecModel::from(heat)),
        peak: peak.into(),
        pronouns: u.pronouns.clone().into(),
socials: ModelRc::new(VecModel::from(links.iter().map(|l| social_link(l)).collect::<Vec<_>>())),
                links: ModelRc::new(VecModel::from(links)),
        fav_groups,
        fav_index,
        has_banner: banner.is_some(),
        banner: banner.unwrap_or_default(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        initial: initial(&u.display_name),
        chips: ModelRc::new(VecModel::from(chips)),
        language_list: ModelRc::new(VecModel::from(languages)),
        badges: ModelRc::new(VecModel::from(badges)),
        is_me,
        avatar_name: avatar_name.into(),
        avatar_detail: avatar_detail.into(),
        has_avatar_picture: avatar_picture.is_some(),
        avatar_picture: avatar_picture.unwrap_or_default(),
        has_group: group.is_some(),
        group_name: group.as_ref().map(|g| g.name.clone()).unwrap_or_default().into(),
        group_detail: group.as_ref().map(|g| format!("{}.{} · {} members", g.short_code, g.discriminator, thousands(g.member_count as u64))).unwrap_or_default().into(),
        group_owner: group.as_ref().is_some_and(|g| g.owner_id == u.id),
        has_group_icon: group_icon.is_some(),
        group_icon: group_icon.unwrap_or_default(),
        has_group_banner: group_banner.is_some(),
        group_banner: group_banner.unwrap_or_default(),
        inst_has: parsed.is_some(),
        inst_world: if inst_world.is_empty() { "Loading…".into() } else { inst_world.into() },
        inst_has_picture: inst_picture.is_some(),
        inst_picture: inst_picture.unwrap_or_default(),
        inst_access: inst_access.into(),
        inst_group: inst_group.into(),
        inst_players: inst_players.into(),
        inst_people: ModelRc::new(VecModel::from(inst_people)),
        inst_rows,
        vrchat_note: u.note.clone().into(),
        stats: ModelRc::new(VecModel::from(stats)),
        info: ModelRc::new(VecModel::from(info)),
        own: ModelRc::new(VecModel::from(own)),
        tab_tiles: ModelRc::new(VecModel::from(tab_tiles)),
        tab_rows,
        tab_message: tab_message.into(),
        tab_total: tab_total.into(),
        json: ModelRc::new(VecModel::from(json)),
        period_index: period,
        active_text: active_text.into(),
        has_overlap,
        overlap: ModelRc::new(VecModel::from(overlap)),
        overlap_text: overlap_text.into(),
        overlap_pct,
        daily: ModelRc::new(VecModel::from(daily)),
        daily_labels: ModelRc::new(VecModel::from(daily_labels)),
        daily_avg: daily_avg.into(),
        top_worlds: ModelRc::new(VecModel::from(top_worlds)),
        top_rows,
        ..own_fields(st, is_me)
    }
}

/// Your own profile's editable values (UI-OWN-01).
fn own_fields(st: &UiState, is_me: bool) -> ProfileView {
    let Some(me) = st.me.as_ref().filter(|_| is_me) else { return ProfileView::default() };
    // Bio, links and languages live on the profile page now, not the user record.
    let page = st.public_profiles.get(&me.id);
    let bio_links = page.map(|p| p.bio_links.clone()).unwrap_or_else(|| me.bio_links.clone());
    let link = |i: usize| SharedString::from(bio_links.get(i).cloned().unwrap_or_default());
    let langs: Vec<String> = page.map(|p| p.language_codes()).unwrap_or_else(|| me.tags.iter().filter_map(|t| t.strip_prefix("language_").map(str::to_string)).collect());
    let home = Location::parse(&me.home_location)
        .map(|l| l.world_id)
        .or_else(|| me.home_location.starts_with("wrld_").then(|| me.home_location.clone()))
        .map(|id| st.world_briefs.get(&id).map(|w| w.name.clone()).unwrap_or(id))
        .unwrap_or_default();
    let mut rep_choices: Vec<SharedString> = vec!["None".into()];
    rep_choices.extend(st.my_groups.iter().map(|g| SharedString::from(g.name.as_str())));
    let rep_index = st.my_groups.iter().position(|g| g.is_representing).map(|i| i as i32 + 1).unwrap_or(0);
    ProfileView {
        rep_choices: ModelRc::new(VecModel::from(rep_choices)),
        rep_index,
        own_cloning: me.allow_avatar_copying,
        own_booping: me.is_booping_enabled,
        own_mutuals: !me.has_shared_connections_opt_out,
        own_discord: !me.has_discord_friends_opt_out,
        edit_pronouns: page.map(|p| p.pronouns.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| me.pronouns.clone()).into(),
        edit_bio: page.map(|p| p.bio.clone()).unwrap_or_else(|| me.bio.clone()).into(),
        edit_link1: link(0),
        edit_link2: link(1),
        edit_link3: link(2),
        edit_languages: langs.join(" ").into(),
        home_world: home.into(),
        ..Default::default()
    }
}


fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / 1_048_576.0)
}

fn world_view(st: &mut UiState, wanted: &mut Vec<Want>) -> WorldView {
    let Some(w) = st.world.clone() else { return WorldView::default() };
    let signed_in = st.me.is_some();
    let url = if w.image_url.is_empty() { w.thumbnail_image_url.clone() } else { w.image_url.clone() };
    let mut pic = picture(st, &url, PICTURE_PX, wanted);
    if pic.is_none() {
        pic = st.pictures.get(&picture_key(&w.thumbnail_image_url, THUMB_PX)).cloned();
    }
    let sizes: Vec<Chip> = st
        .world_sizes
        .get(&w.id)
        .map(|v| v.iter().map(|(p, b)| chip(megabytes(*b), if p == "PC" { rgb(0x60a5fa) } else { rgb(0x4ade80) }, if p == "PC" { 1 } else { 2 })).collect())
        .unwrap_or_default();
    let capacity = if w.recommended_capacity > 0 && w.recommended_capacity != w.capacity {
        format!("{} ({})", w.recommended_capacity, w.capacity)
    } else {
        w.capacity.to_string()
    };
    let mut info = vec![
        pair("Created", short_date(&w.created_at).map(|_| iso_ago(&w.created_at)).unwrap_or_default()),
        pair("Last updated", short_date(&w.updated_at).map(|_| format!("{} ago", iso_ago(&w.updated_at))).unwrap_or_default()),
        pair("Capacity", capacity),
        pair("Visits", if w.visits > 0 { thousands(w.visits) } else { String::new() }),
        pair("Favorites", if w.favorites > 0 { thousands(w.favorites) } else { String::new() }),
        pair("Popularity · heat", if w.popularity > 0 || w.heat > 0 { format!("{} · {}", w.popularity, w.heat) } else { String::new() }),
    ];
    if let Some(d) = short_date(&w.publication_date) {
        info.push(pair("Published", d));
    }
    let platforms = vrclc_core::api::platform_list(&w.unity_packages);
    if !platforms.is_empty() {
        info.push(pair("Platforms", platforms));
    }
    let (visits, last, minutes) = st.history.as_ref().and_then(|h| h.world_stats(&w.id).ok()).unwrap_or((0, None, 0));
    let local = vec![
        pair("Last visited", last.map(|t| format!("{} ago", ago(t))).unwrap_or_default()),
        pair("Visit count", if visits > 0 { visits.to_string() } else { String::new() }),
        pair("Time spent", if minutes > 0 { duration_words(minutes) } else { String::new() }),
    ];
    // Instances: the public ones VRChat lists, plus any your friends are in.
    let mut locations: Vec<(String, Option<u32>)> = w.instances.iter().map(|(id, n)| (format!("{}:{id}", w.id), Some(*n))).collect();
    for v in &st.friends {
        if let Presence::InGame { location } = &v.friend.presence {
            if location.starts_with(&format!("{}:", w.id)) && !locations.iter().any(|(l, _)| l == location) {
                locations.push((location.clone(), None));
            }
        }
    }
    let mut rows = Vec::new();
    for (loc, count) in &locations {
        let l = Location::parse(loc);
        let info = st.instance_infos.get(loc);
        let people = friends_at(st, loc);
        let (tiles, trows) = person_tiles(st, &people, wanted);
        let users = info.map(|i| i.user_count).or(*count);
        let cap = info.map(|i| i.capacity).filter(|c| *c > 0).unwrap_or(w.capacity);
        let group = l.as_ref().and_then(|l| instance_group(st, l, info, wanted)).map(|g| format!(" ({g})")).unwrap_or_default();
        rows.push(InstanceRow {
            region: l.as_ref().and_then(|l| l.region.clone()).unwrap_or_else(|| "us".into()).to_uppercase().into(),
            title: l.as_ref().map(|l| format!("{} · #{}{group}", l.access, l.instance_name)).unwrap_or_else(|| loc.clone()).into(),
            detail: match users {
                Some(n) => format!("{n}/{cap}"),
                None => format!("{} friend{}", people.len(), if people.len() == 1 { "" } else { "s" }),
            }
            .into(),
            people: ModelRc::new(VecModel::from(tiles)),
            rows: trows,
            age_gate: info.is_some_and(|i| i.age_gate),
        });
        if count.is_none() && info.is_none() {
            wanted.push(Want::Command(Command::LoadInstanceInfo { location: loc.clone() }));
        }
    }
    st.world_locations = locations.into_iter().map(|(l, _)| l).collect();
    let badge = if w.tags.iter().any(|t| t == "system_labs") { "Community Labs" } else { "" };
    let current = st.favorites.worlds.iter().find(|f| f.id == w.id).map(|f| f.favorite_group.as_str());
    let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::World, current);
    let memo = st.history.as_ref().and_then(|h| h.note(&w.id).ok().flatten()).unwrap_or_default();
    let tab = with_d(|d| d.tab);
    WorldView {
        open: true,
        name: w.name.clone().into(),
        author: w.author_name.clone().into(),
        stats: SharedString::new(),
        description: w.description.clone().into(),
        instances: ModelRc::default(),
        signed_in,
        is_favorite: current.is_some(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        facts: SharedString::new(),
        badge: badge.into(),
        tags: vrclc_core::api::author_tags(&w.tags).join(", ").into(),
        fav_groups,
        fav_index,
        release: match w.release_status.as_str() {
            "public" => "Public",
            "private" => "Private",
            _ => "",
        }
        .into(),
        sizes: ModelRc::new(VecModel::from(sizes)),
        info: ModelRc::new(VecModel::from(info)),
        local: ModelRc::new(VecModel::from(local)),
        memo: memo.into(),
        public_count: w.public_occupants as i32,
        private_count: w.private_occupants as i32,
        rich_instances: ModelRc::new(VecModel::from(rows)),
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(st.json.get(&w.id)) } else { Vec::new() })),
    }
}

/// The group page's membership button for your status (`membershipStatus`) and the group's
/// join setting: (label, action) with action 1 join, 2 leave, 3 take back a request.
fn membership_button(status: &str, member: bool, owner: bool, join_state: &str) -> (&'static str, i32) {
    match status {
        _ if owner => ("", 0), // owners can't leave their own group
        "member" => ("Leave group", 2),
        _ if member => ("Leave group", 2),
        "requested" => ("Cancel request", 3),
        "invited" => ("Accept invite", 1),
        "banned" | "userblocked" => ("", 0),
        _ => match join_state {
            "open" => ("Join group", 1),
            "request" => ("Request to join", 1),
            _ => ("", 0),
        },
    }
}

/// The group's view plus its member and ban rows (turned into lists by the caller).
fn group_view(st: &UiState, wanted: &mut Vec<Want>) -> (GroupView, Vec<crate::lists::Item>, Vec<crate::lists::Item>) {
    let Some(d) = &st.group else { return (GroupView::default(), Vec::new(), Vec::new()) };
    let g = &d.group;
    let mine = st.my_groups.iter().find(|m| m.group_id == g.id);
    let banner_url = if g.banner_url.is_empty() { mine.map(|m| m.banner_url.clone()).unwrap_or_default() } else { g.banner_url.clone() };
    let icon_url = if g.icon_url.is_empty() { mine.map(|m| m.icon_url.clone()).unwrap_or_default() } else { g.icon_url.clone() };
    let banner = picture(st, &banner_url, PICTURE_PX, wanted);
    let icon = picture(st, &icon_url, ICON_PX, wanted);
    let mut chips = vec![chip(if g.privacy == "private" { "Private" } else { "Public" }, NEUTRAL, 4)];
    let join = match g.join_state.as_str() {
        "open" => "Open",
        "request" => "Request",
        "invite" => "Invite",
        "closed" => "Closed",
        _ => "",
    };
    if !join.is_empty() {
        chips.push(chip(join, NEUTRAL, 0));
    }
    if mine.is_some() {
        chips.push(chip("Joined", rgb(0x4ade80), 0));
    }
    for l in &g.languages {
        chips.push(chip(language_name(l), NEUTRAL, 0));
    }
    let info = vec![
        pair("Short code", if g.short_code.is_empty() { String::new() } else { format!("{}.{}", g.short_code, g.discriminator) }),
        pair("Members", thousands(g.member_count as u64)),
        pair("Online members", thousands(g.online_member_count as u64)),
        pair("Created", if g.created_at.is_empty() { String::new() } else { iso_ago(&g.created_at) }),
    ];
    let (visits, last) = st.history.as_ref().and_then(|h| h.group_stats(&g.id).ok()).unwrap_or((0, None));
    let local = vec![pair("Last visited", last.map(|t| format!("{} ago", ago(t))).unwrap_or_default()), pair("Join count", if visits > 0 { visits.to_string() } else { String::new() })];
    let mut member = Vec::new();
    if let Some(m) = d.json.get("myMember").filter(|m| !m.is_null()) {
        let text = |k: &str| m.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        member.push(pair("Visibility", match text("visibility").as_str() {
            "visible" => "Everyone".to_string(),
            "friends" => "Friends".to_string(),
            "hidden" => "Hidden".to_string(),
            other => other.to_string(),
        }));
        member.push(pair("Joined at", iso_ago(&text("joinedAt"))));
        let roles: Vec<String> = m
            .get("roleIds")
            .and_then(|r| r.as_array())
            .map(|a| a.iter().filter_map(|id| id.as_str()).filter_map(|id| d.roles.iter().find(|r| r.id == id).map(|r| r.name.clone())).collect())
            .unwrap_or_default();
        member.push(pair("Roles", roles.join(", ")));
    }
    let owner = st
        .friends
        .iter()
        .find(|v| v.friend.user.id == g.owner_id)
        .map(|v| v.friend.user.display_name.clone())
        .or_else(|| st.me.as_ref().filter(|m| m.id == g.owner_id).map(|m| m.display_name.clone()))
        .unwrap_or_default();
    let posts: Vec<ResultRow> = d
        .posts
        .iter()
        .map(|p| {
            let date = chrono::DateTime::parse_from_rfc3339(&p.created_at).map(|t| t.format("%b %-d").to_string()).unwrap_or_default();
            let title = if p.title.is_empty() { "Post".to_string() } else { p.title.clone() };
            ResultRow { title: format!("{date} · {title}").to_uppercase().into(), detail: p.text.clone().into() }
        })
        .collect();
    let photos: Vec<Tile> = d
        .photos
        .iter()
        .take(60)
        .enumerate()
        .map(|(i, url)| {
            let pic = picture(st, url, THUMB_PX, wanted);
            Tile { has_picture: pic.is_some(), picture: pic.unwrap_or_default(), col: (i % 3) as i32, row: (i / 3) as i32, ..Default::default() }
        })
        .collect();
    let photo_rows = d.photos.len().min(60).div_ceil(3) as i32;
    let announcement = d.announcement.as_ref().map(|a| if a.title.is_empty() { a.text.clone() } else { format!("{}\n\n{}", a.title, a.text) }).unwrap_or_default();
    let links: Vec<SharedString> = g.links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
    let mut bans = member_items(d.bans.as_deref().unwrap_or_default(), "Banned");
    for b in &mut bans {
        b.row.action = "Unban".into();
    }
    let mut member_rows = member_items(&d.members, "Joined");
    if crate::group_admin_ui::can_manage_members(st) {
        for m in &mut member_rows {
            m.row.action = "Manage".into();
        }
    }
    let is_owner = st.me.as_ref().is_some_and(|m| m.id == g.owner_id);
    let status = d.json.get("membershipStatus").and_then(|x| x.as_str()).unwrap_or("");
    let (join_label, join_action) = membership_button(status, mine.is_some(), is_owner, &g.join_state);
    let tab = with_d(|dd| dd.tab);
    let view = GroupView {
        open: true,
        name: g.name.clone().into(),
        code: format!("{}.{}", g.short_code, g.discriminator).into(),
        stats: format!("{} members · {} online now", thousands(g.member_count as u64), thousands(g.online_member_count as u64)).into(),
        description: g.description.clone().into(),
        representing: mine.is_some_and(|m| m.is_representing),
        is_member: mine.is_some(),
        posts: ModelRc::new(VecModel::from(posts)),
        more_members: st.more_members,
        can_moderate: d.bans.is_some(),
        members: Default::default(),
        bans: Default::default(),
        has_banner: banner.is_some(),
        banner: banner.unwrap_or_default(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        facts: SharedString::new(),
        rules: g.rules.clone().into(),
        links: ModelRc::new(VecModel::from(links)),
        owner: owner.into(),
        is_owner: st.me.as_ref().is_some_and(|m| m.id == g.owner_id),
        join_label: join_label.into(),
        join_action,
        chips: ModelRc::new(VecModel::from(chips)),
        info: ModelRc::new(VecModel::from(info)),
        local: ModelRc::new(VecModel::from(local)),
        member: ModelRc::new(VecModel::from(member)),
        announcement: announcement.into(),
        photos: ModelRc::new(VecModel::from(photos)),
        photo_rows,
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(Some(&d.json).filter(|j| !j.is_null())) } else { Vec::new() })),
    };
    (view, member_rows, bans)
}

fn avatar_view(st: &UiState, wanted: &mut Vec<Want>) -> AvatarView {
    let Some(a) = &st.avatar else { return AvatarView::default() };
    let url = if a.image_url.is_empty() { a.thumbnail_image_url.clone() } else { a.image_url.clone() };
    let mut pic = picture(st, &url, PICTURE_PX, wanted);
    if pic.is_none() {
        pic = st.pictures.get(&picture_key(&a.thumbnail_image_url, THUMB_PX)).cloned();
    }
    let platforms: Vec<String> = ["standalonewindows", "android", "ios"]
        .iter()
        .filter_map(|p| {
            let pkg = a.unity_packages.iter().find(|u| u.platform == *p && !u.performance_rating.is_empty()).or_else(|| a.unity_packages.iter().find(|u| u.platform == *p))?;
            let word = match *p {
                "standalonewindows" => "PC",
                "android" => "Android",
                _ => "iOS",
            };
            Some(if pkg.performance_rating.is_empty() || pkg.performance_rating == "None" {
                word.to_string()
            } else {
                format!("{word} ({})", crate::account_ui::performance_words(&pkg.performance_rating))
            })
        })
        .collect();
    let info = vec![
        pair("Release", match a.release_status.as_str() {
            "public" => "Public",
            "private" => "Private",
            _ => "",
        }),
        pair("Version", if a.version > 0 { a.version.to_string() } else { String::new() }),
        pair("Uploaded", short_date(&a.created_at).unwrap_or_default()),
        pair("Updated", short_date(&a.updated_at).map(|_| format!("{} ago", iso_ago(&a.updated_at))).unwrap_or_default()),
    ];
    let current = st.favorites.avatars.iter().find(|f| f.id == a.id).map(|f| f.favorite_group.as_str());
    let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::Avatar, current);
    let tab = with_d(|d| d.tab);
    AvatarView {
        name: (if a.name.is_empty() { "Avatar" } else { &a.name }).into(),
        author: a.author_name.clone().into(),
        description: a.description.clone().into(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        facts: SharedString::new(),
        platforms: platforms.join(", ").into(),
        tags: vrclc_core::api::author_tags(&a.tags).join(", ").into(),
        fav_groups,
        fav_index,
        info: ModelRc::new(VecModel::from(info)),
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(st.json.get(&a.id)) } else { Vec::new() })),
    }
}

// ------------------------------------------------------------------ JSON tree

/// What the JSON tab shows unfolded at first: the top level and, for players, both the user
/// record and the profile page under it.
fn json_open_default() -> HashSet<String> {
    HashSet::from([String::new(), "/user".into(), "/profile".into()])
}

fn json_rows(json: Option<&serde_json::Value>) -> Vec<JsonRow> {
    let Some(json) = json else { return vec![JsonRow { value: "Loading…".into(), kind: 2, ..Default::default() }] };
    let open = with_d(|d| d.json_open.clone());
    let mut out = Vec::new();
    flatten(json, None, String::new(), 0, &open, false, &mut out);
    out
}

fn flatten(v: &serde_json::Value, key: Option<&str>, path: String, depth: i32, open: &HashSet<String>, comma: bool, out: &mut Vec<JsonRow>) {
    use serde_json::Value;
    let key_s: SharedString = key.unwrap_or("").into();
    let row = |value: String, kind: i32, foldable: bool| JsonRow { depth, key: key_s.clone(), value: value.into(), kind, foldable, path: path.as_str().into(), comma };
    match v {
        Value::String(s) => {
            let mut t = serde_json::to_string(s).unwrap_or_default();
            if t.len() > 400 {
                t.truncate(400);
                t.push('…');
            }
            out.push(row(t, 0, false));
        }
        Value::Number(n) => out.push(row(n.to_string(), 1, false)),
        Value::Bool(b) => out.push(row(b.to_string(), 2, false)),
        Value::Null => out.push(row("null".into(), 2, false)),
        Value::Array(a) => {
            if !open.contains(&path) {
                out.push(row(if a.is_empty() { "[]".into() } else { "[…]".into() }, if a.is_empty() { 2 } else { 5 }, !a.is_empty()));
                return;
            }
            out.push(row("[".into(), 3, true));
            for (i, item) in a.iter().enumerate() {
                flatten(item, None, format!("{path}/{i}"), depth + 1, open, i + 1 < a.len(), out);
            }
            out.push(JsonRow { depth, value: "]".into(), kind: 4, comma, ..Default::default() });
        }
        Value::Object(o) => {
            if !open.contains(&path) {
                out.push(row(if o.is_empty() { "{}".into() } else { "{…}".into() }, if o.is_empty() { 2 } else { 5 }, !o.is_empty()));
                return;
            }
            out.push(row("{".into(), 3, true));
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            for (i, k) in keys.iter().enumerate() {
                flatten(&o[*k], Some(k), format!("{path}/{k}"), depth + 1, open, i + 1 < keys.len(), out);
            }
            out.push(JsonRow { depth, value: "}".into(), kind: 4, comma, ..Default::default() });
        }
    }
}

/// Sorts a bio link by site, for its icon and tooltip (UI-DET-PERSON-01).
pub(crate) fn social_link(url: &str) -> SocialLink {
    let (site, name) = link_site(url);
    let bare = url.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/');
    SocialLink { url: url.into(), site: site.into(), tip: format!("{name} · {bare}").into() }
}

/// The icon key and site name for a link, from its host. Unknown sites are "web".
fn link_site(url: &str) -> (&'static str, &'static str) {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let host = host.rsplit_once('@').map_or(host.as_str(), |(_, h)| h).split(':').next().unwrap_or("").to_string();
    let is = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    const SITES: &[(&[&str], &str, &str)] = &[
        (&["x.com", "twitter.com", "fxtwitter.com", "vxtwitter.com"], "x", "X (Twitter)"),
        (&["youtube.com", "youtu.be"], "youtube", "YouTube"),
        (&["twitch.tv"], "twitch", "Twitch"),
        (&["discord.gg", "discord.com", "discordapp.com"], "discord", "Discord"),
        (&["instagram.com"], "instagram", "Instagram"),
        (&["tiktok.com"], "tiktok", "TikTok"),
        (&["bsky.app"], "bluesky", "Bluesky"),
        (&["github.com"], "github", "GitHub"),
        (&["patreon.com"], "patreon", "Patreon"),
        (&["ko-fi.com"], "kofi", "Ko-fi"),
        (&["kick.com"], "kick", "Kick"),
        (&["reddit.com"], "reddit", "Reddit"),
        (&["steamcommunity.com", "steampowered.com"], "steam", "Steam"),
        (&["facebook.com", "fb.com"], "facebook", "Facebook"),
        (&["spotify.com", "soundcloud.com", "bandcamp.com"], "music", "Music"),
        (&["booth.pm", "gumroad.com", "jinxxy.com", "payhip.com", "itch.io", "etsy.com"], "shop", "Shop"),
        (&["linktr.ee", "carrd.co", "beacons.ai", "lnk.bio", "solo.to", "allmylinks.com"], "links", "Links"),
    ];
    SITES.iter().find(|(domains, _, _)| domains.iter().any(|d| is(d))).map_or(("web", "Website"), |(_, key, name)| (*key, *name))
}

/// Keeps `History` in scope for doc links.
#[allow(dead_code)]
fn _uses(_: &History) {}

#[cfg(test)]
mod tests {
    #[test]
    fn group_membership_button_follows_status_and_join_setting() {
        assert_eq!(membership_button("", false, false, "open"), ("Join group", 1));
        assert_eq!(membership_button("inactive", false, false, "request"), ("Request to join", 1));
        assert_eq!(membership_button("", false, false, "invite"), ("", 0));
        assert_eq!(membership_button("", false, false, "closed"), ("", 0));
        assert_eq!(membership_button("invited", false, false, "invite"), ("Accept invite", 1));
        assert_eq!(membership_button("requested", false, false, "request"), ("Cancel request", 3));
        assert_eq!(membership_button("member", true, false, "open"), ("Leave group", 2));
        assert_eq!(membership_button("member", true, true, "open"), ("", 0));
        assert_eq!(membership_button("banned", false, false, "open"), ("", 0));
    }

    #[test]
    fn bio_links_are_sorted_by_site() {
        assert_eq!(super::link_site("https://x.com/someone"), ("x", "X (Twitter)"));
        assert_eq!(super::link_site("https://www.youtube.com/@someone"), ("youtube", "YouTube"));
        assert_eq!(super::link_site("youtu.be/abc"), ("youtube", "YouTube"));
        assert_eq!(super::link_site("https://someone.carrd.co"), ("links", "Links"));
        assert_eq!(super::link_site("https://notyoutube.com/x"), ("web", "Website"));
        assert_eq!(super::link_site("https://example.com/?u=x.com"), ("web", "Website"));
        assert_eq!(super::social_link("https://www.twitch.tv/someone/").tip.as_str(), "Twitch · twitch.tv/someone");
    }

    use super::*;

    #[test]
    fn spans_read_naturally() {
        assert_eq!(span(5), "5 mins");
        assert_eq!(span(65), "1 hour, 5 mins");
        assert_eq!(span(60 * 24 * 3 + 120), "3 days, 2 hours");
        assert_eq!(span(525_600 + 43_200 * 9), "1 year, 9 months");
    }

    #[test]
    fn json_folds() {
        let v: serde_json::Value = serde_json::json!({ "a": 1, "b": { "c": "x" }, "d": [] });
        let open = HashSet::from([String::new()]);
        let mut out = Vec::new();
        flatten(&v, None, String::new(), 0, &open, false, &mut out);
        let text: Vec<String> = out.iter().map(|r| format!("{}{}:{}", r.depth, r.key, r.value)).collect();
        assert_eq!(text, ["0:{", "1a:1", "1b:{…}", "1d:[]", "0:}"]);
        let open = HashSet::from([String::new(), "/b".to_string()]);
        let mut out = Vec::new();
        flatten(&v, None, String::new(), 0, &open, false, &mut out);
        assert!(out.iter().any(|r| r.key == "c" && r.value == "\"x\""));
    }
}
