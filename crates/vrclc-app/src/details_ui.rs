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
    ProfileSubject, UiState, duration_words, fav_choices, joinable_location, language_name, open_in_browser, pick_favorite,
    picked_slot, platform_words, send, short_date, thousands, toast, with_state,
};
use crate::picture_cache::{ICON_PX, PICTURE_PX, THUMB_PX, initial, picture_key};
use crate::{AvatarView, Chip, Clip, Details, GroupView, InfoPair, InstanceRow, JsonRow, MainWindow, ProfileView, ResultRow, SocialLink, Tile, WorldView};

mod avatar;
mod group;
mod json;
mod person;
mod world;

use avatar::*;
use group::*;
use json::*;
use person::*;
use world::*;
pub(crate) use person::social_link;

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
    let weak = ui.as_weak();
    d.on_save_vrchat_note(move |note| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            // Shown at once; VRChat's copy catches up when the profile next loads.
            let note = note.trim().to_string();
            with_state(|st| {
                if let Some(p) = st.profile.as_mut() {
                    p.user.note = note.clone();
                }
                if let Some(u) = st.user_cache.get_mut(&user_id) {
                    u.note = note.clone();
                }
            });
            send(Command::SetUserNote { user_id, note });
            if let Some(ui) = weak.upgrade() {
                refresh(&ui);
            }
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
    let weak = ui.as_weak();
    d.on_profile_favorite(move |i| {
        let cmd = with_state(|st| {
            let u = st.profile.as_ref()?.user.clone();
            pick_favorite(st, FavoriteKind::Friend, (&u.id, &u.display_name, &u.status_description, u.icon_url()), i)
        });
        picked(&weak, cmd);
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
    let weak = ui.as_weak();
    d.on_world_favorite(move |i| {
        let cmd = with_state(|st| {
            let w = st.world.clone()?;
            pick_favorite(st, FavoriteKind::World, (&w.id, &w.name, &format!("by {}", w.author_name), &w.thumbnail_image_url), i)
        });
        picked(&weak, cmd);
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
    let weak = ui.as_weak();
    d.on_group_visibility(move |i| {
        let Some(&visibility) = group::VISIBILITIES.get(i.max(0) as usize) else { return };
        let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) else { return };
        // Shown at once; the reloaded group list confirms it.
        with_state(|st| {
            if let Some(m) = st.my_groups.iter_mut().find(|m| m.group_id == group_id) {
                m.member_visibility = visibility.to_string();
            }
        });
        send(Command::SetMembershipVisibility { group_id, visibility: visibility.to_string() });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    d.on_group_subscribe(move |which, on| {
        let field = if which == 0 { group::POSTS_FIELD } else { group::EVENTS_FIELD };
        // Shown at once; the reloaded group confirms it.
        let Some(Some(group_id)) = with_state(|st| {
            st.group.as_mut().map(|g| {
                if let Some(m) = g.json.get_mut("myMember").and_then(|m| m.as_object_mut()) {
                    m.insert(field.into(), on.into());
                }
                g.group.id.clone()
            })
        }) else {
            return;
        };
        let (posts, events) = if which == 0 { (Some(on), None) } else { (None, Some(on)) };
        send(Command::SetGroupSubscriptions { group_id, posts, events });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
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
    d.on_group_import_bans(|text| {
        let ids = user_ids_in(&text);
        if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
            if !ids.is_empty() {
                send(Command::ImportBans { group_id, user_ids: ids });
            }
        }
    });
    d.on_count_ids(|text| user_ids_in(&text).len() as i32);
    // Avatars
    d.on_use_avatar(|| {
        if let Some(Some(id)) = with_state(|st| st.avatar.as_ref().map(|a| a.id.clone())) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    let weak = ui.as_weak();
    d.on_avatar_favorite(move |i| {
        let cmd = with_state(|st| {
            let a = st.avatar.clone()?;
            pick_favorite(st, FavoriteKind::Avatar, (&a.id, &a.name, &a.author_name, &a.thumbnail_image_url), i)
        });
        picked(&weak, cmd);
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
        // Same list as the profile's choices (see `representable`).
        let (current, chosen) = with_state(|st| {
            let current = st.my_groups.iter().find(|g| g.is_representing).map(|g| g.group_id.clone());
            let chosen = (i > 0).then(|| representable(st).get(i as usize - 1).map(|g| g.group_id.clone())).flatten();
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
    let started = std::time::Instant::now();
    refresh_now(ui);
    // Drawing the page happens on the window's thread: a slow one freezes clicks.
    let took = started.elapsed();
    if took > std::time::Duration::from_millis(30) {
        vrclc_core::applog::info(&format!("slow: details page built in {} ms", took.as_millis()));
    }
}

fn refresh_now(ui: &MainWindow) {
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
            if let Some(view) = with_state(|st| group_view(st, &mut wanted)) {
                g.set_group(view);
                crate::pages_ui::group_tables(ui);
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

















/// After a ★ pick: send the VRChat change, or (a local group, already changed) redraw.
fn picked(weak: &slint::Weak<MainWindow>, cmd: Option<Option<Command>>) {
    match cmd.flatten() {
        Some(cmd) => send(cmd),
        None => {
            if let Some(ui) = weak.upgrade() {
                refresh(&ui);
                crate::pages_ui::refresh(&ui);
            }
        }
    }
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

/// Your groups that can be shown on your profile, in the order the profile's Represented
/// Group choices list them (after "None"): public memberships, plus the one shown now.
pub(crate) fn representable(st: &UiState) -> Vec<&vrclc_core::api::MyGroup> {
    st.my_groups.iter().filter(|g| g.can_represent() || g.is_representing).collect()
}
