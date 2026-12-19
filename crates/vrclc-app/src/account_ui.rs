//! Connects the account-driven tabs (Friends, Search, Feed, Account) to the core's
//! account task. The task runs on its own thread with a Tokio runtime, so network waits
//! never freeze the window; its updates are applied here on the UI thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Local, NaiveDateTime};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel};
use tokio::sync::mpsc;
use vrclc_core::account::{self, AccountConfig, Command, FavoritesView, FriendView, GroupDetail, Update};
use vrclc_core::api::{
    Avatar, CurrentUser, FavoriteKind, LimitedUser, LimitedWorld, MessageKind, MyGroup, SavedMessage, Status,
    TwoFactorMethod, World,
};
use vrclc_core::friends::{Friend, FriendChange, Presence};
use vrclc_core::friends_list::{self, FavoriteGroupInfo};
use vrclc_core::images::{PictureRequest, PictureResult};
use vrclc_core::notify::notices_for;
use vrclc_core::pipeline::Notification;
use vrclc_core::process::vrchat_running;
use vrclc_core::secrets::SecretStore;
use vrclc_core::settings::StatusPreset;
use vrclc_core::{History, Location, Settings};

use crate::picture_cache::{self as lists, ICON_PX, picture_key};
use crate::{Details, MyStatus, FriendRow, MainWindow, MessageRow, NoticeRow};

mod friends_panel;
mod notices;
mod pictures;
mod updates;
mod words;

use notices::*;
use pictures::*;
use updates::*;
use words::*;
pub(crate) use friends_panel::{show_my_groups, friends_for_alerts, set_my_world, show_friends};
pub(crate) use notices::{show_notices};
pub(crate) use pictures::{round_icon};
pub(crate) use words::{duration_words, language_name, performance_words, place_text, platform_words, short_date, thousands};

/// How many friends one favorite group holds (VRChat's limit; shown as "used/total").
const FRIEND_GROUP_LIMIT: usize = 150;

/// How many feed and log rows to keep on screen.
/// How long a short message after an action stays in the status bar.
const TOAST_TIME: Duration = Duration::from_secs(6);

/// Who the profile panel is showing.
pub(crate) struct ProfileSubject {
    pub(crate) user: LimitedUser,
    pub(crate) presence: Option<Presence>,
    pub(crate) world_name: Option<String>,
    pub(crate) is_friend: bool,
}

pub(crate) struct UiState {
    pub(crate) tx: mpsc::Sender<Command>,
    pub(crate) settings: Arc<Mutex<Settings>>,
    /// The instance the game log says you're in, shared with the Instance tab.
    pub(crate) my_location: Rc<RefCell<Option<String>>>,
    /// Your current world's name, from the game log (for the ME row).
    pub(crate) my_world: Option<String>,
    pub(crate) history: Option<History>,
    pub(crate) two_factor_methods: Vec<TwoFactorMethod>,
    pub(crate) me: Option<Box<CurrentUser>>,
    pub(crate) friends: Vec<FriendView>,
    pub(crate) people: Vec<LimitedUser>,
    pub(crate) worlds: Vec<LimitedWorld>,
    /// The world the world panel shows (search result first, full details once loaded).
    pub(crate) world: Option<World>,
    pub(crate) favorites: FavoritesView,
    pub(crate) my_avatars: Vec<Avatar>,
    pub(crate) my_groups: Vec<MyGroup>,
    pub(crate) invite_messages: Vec<SavedMessage>,
    pub(crate) request_messages: Vec<SavedMessage>,
    pub(crate) group: Option<GroupDetail>,
    /// Whether the last page of members was full, so there may be more.
    pub(crate) more_members: bool,
    pub(crate) notices: Vec<Notification>,
    /// The IDs of the notifications in the bell's list, in its order.
    pub(crate) notice_ids: Vec<String>,
    pub(crate) profile: Option<ProfileSubject>,
    pub(crate) toast_timer: Timer,
    /// Loaded pictures, by `picture_key`.
    pub(crate) pictures: crate::picture_cache::PictureCache,
    /// The last search asked for; results for any other are stale (searches run side by side).
    pub(crate) search_query: String,
    /// The friends list as shown, updated in place when pictures arrive.
    pub(crate) friend_rows: Rc<VecModel<FriendRow>>,
    /// Which friend rows show which icon URL.
    pub(crate) icon_rows: HashMap<String, Vec<usize>>,
    /// The avatar the details popup shows.
    pub(crate) avatar: Option<Avatar>,
    /// The picture the viewer is showing (or waiting for), at full size.
    pub(crate) viewer_url: Option<String>,
    /// Folded sections of the Favorites and Avatars lists, as "list/key".
    /// Raw API data for the details views, by ID.
    pub(crate) json: HashMap<String, serde_json::Value>,
    /// Represented groups, by user ID (`None`: none).
    pub(crate) represented: HashMap<String, Option<vrclc_core::api::RepresentedGroup>>,
    /// Loaded person tabs, by (user ID, tab).
    pub(crate) user_tabs: HashMap<(String, i32), Result<Vec<vrclc_core::account::TabItem>, String>>,
    /// Download sizes by world ID.
    pub(crate) world_sizes: HashMap<String, Vec<(String, u64)>>,
    /// Worlds by ID, for places that show a world without opening it.
    pub(crate) world_briefs: HashMap<String, World>,
    /// Group names by `grp_…` ID, for group instances (`None`: VRChat wouldn't say).
    pub(crate) group_names: HashMap<String, Option<String>>,
    /// Group icon addresses by ID, looked up with the names (Notifications' Photo column).
    pub(crate) group_icons: HashMap<String, String>,
    /// Group search results.
    pub(crate) group_results: Vec<vrclc_core::api::Group>,
    pub(crate) moderations: Vec<vrclc_core::api::PlayerModeration>,
    /// Profiles fetched for tables (players who aren't friends, missing entries).
    pub(crate) user_cache: HashMap<String, LimitedUser>,
    /// Profile pages (bio, links, languages, public favorite lists) by user ID.
    pub(crate) public_profiles: HashMap<String, vrclc_core::api::PublicProfile>,
    pub(crate) user_cache_requested: std::collections::HashSet<String>,
    pub(crate) mutual_counts: HashMap<String, usize>,
    /// Live instance details by location.
    pub(crate) instance_infos: HashMap<String, vrclc_core::api::InstanceInfo>,
    /// The instances the world view lists, in order (for Join).
    pub(crate) world_locations: Vec<String>,
}



thread_local! {
    // Lives on the UI thread; every callback and update runs there.
    static STATE: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut UiState) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

pub fn start(ui: &MainWindow, settings: Arc<Mutex<Settings>>, tray_running: Arc<AtomicBool>, my_location: Rc<RefCell<Option<String>>>) {
    let (tx, rx) = mpsc::channel::<Command>(32);

    let weak = ui.as_weak();
    let tray_window = ui.as_weak();
    let run_in_tray = settings.lock().unwrap().run_in_tray;
    let notify_settings = settings.clone();
    std::thread::Builder::new()
        .name("vrclc-account".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("Tokio runtime");
            rt.block_on(async move {
                if run_in_tray {
                    use ksni::TrayMethods;
                    match (crate::tray::AppTray { window: tray_window }).spawn().await {
                        Ok(handle) => {
                            tray_running.store(true, Ordering::SeqCst);
                            // Keep the tray alive for the life of the app.
                            std::mem::forget(handle);
                        }
                        Err(e) => eprintln!("No tray available ({e}); VRC-LC will quit when its window closes."),
                    }
                }
                let store = SecretStore::detect().await;
                account::run(AccountConfig::default(), store, rx, move |update| {
                    // One list of types for both places: the desktop (if on) and VR pop-ups
                    // (the overlay shows them if its pop-ups are on).
                    let rules = notify_settings.lock().unwrap().notifications.clone();
                    let notices = notices_for(&update, &rules);
                    if rules.enabled {
                        for notice in &notices {
                            crate::brand::notify(notice.title.clone(), notice.body.clone());
                        }
                    }
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        for notice in notices {
                            crate::overlay_ui::toast(notice.title, notice.body);
                        }
                        apply(&ui, update)
                    });
                })
                .await;
            });
        })
        .expect("account thread");

    let history = History::default_path().and_then(|p| History::open(&p).ok());
    let state = UiState {
        tx: tx.clone(),
        settings,
        my_location,
        my_world: None,
        history,
        two_factor_methods: Vec::new(),
        me: None,
        friends: Vec::new(),
        people: Vec::new(),
        worlds: Vec::new(),
        world: None,
        favorites: FavoritesView::default(),
        my_avatars: Vec::new(),
        my_groups: Vec::new(),
        invite_messages: Vec::new(),
        request_messages: Vec::new(),
        group: None,
        more_members: false,
        notices: Vec::new(),
        notice_ids: Vec::new(),
        profile: None,
        toast_timer: Timer::default(),
        pictures: crate::picture_cache::PictureCache::new(),
        search_query: String::new(),
        friend_rows: Rc::new(VecModel::default()),
        icon_rows: HashMap::new(),
        viewer_url: None,
        avatar: None,
        json: HashMap::new(),
        represented: HashMap::new(),
        user_tabs: HashMap::new(),
        world_sizes: HashMap::new(),
        world_briefs: HashMap::new(),
        group_names: HashMap::new(),
        group_icons: HashMap::new(),
        group_results: Vec::new(),
        moderations: Vec::new(),
        user_cache: HashMap::new(),
        public_profiles: HashMap::new(),
        user_cache_requested: Default::default(),
        mutual_counts: HashMap::new(),
        instance_infos: HashMap::new(),
        world_locations: Vec::new(),
    };
    {
        let l = state.settings.lock().unwrap().friends_list.clone();
        ui.set_friends_group_favorites(l.favorite_groups);
        ui.set_friends_group_by_status(l.by_status);
        ui.set_friends_show_offline(l.show_offline);
        ui.set_friends_show_elsewhere(l.show_elsewhere);
    }
    ui.set_friends(ModelRc::from(state.friend_rows.clone()));
    STATE.with(|s| *s.borrow_mut() = Some(state));
    show_presets(ui);
    connect_callbacks(ui);
    crate::details_ui::connect(ui);
    crate::group_admin_ui::connect(ui);
    crate::pages_ui::start(ui);
}

/// Tells the account task where you are, for Discord Rich Presence.
pub fn update_presence(input: Option<vrclc_core::discord::PresenceInput>) {
    let settings = with_state(|st| st.settings.lock().unwrap().discord.clone());
    if let Some(settings) = settings {
        send(Command::Presence { input, settings });
    }
}



pub(crate) fn send(cmd: Command) {
    with_state(|st| {
        let _ = st.tx.try_send(cmd);
    });
}

fn connect_callbacks(ui: &MainWindow) {
    ui.on_sign_in(|user, pass| send(Command::SignIn { username: user.to_string(), password: pass.to_string() }));
    ui.on_verify(|index, code| {
        if let Some(Some(method)) = with_state(|st| st.two_factor_methods.get(index.max(0) as usize).copied()) {
            send(Command::Verify { method, code: code.to_string() });
        }
    });
    ui.on_sign_out(|| send(Command::SignOut));
    ui.on_refresh_friends(|| send(Command::RefreshFriends));
    let weak = ui.as_weak();
    ui.on_quick_search(move |q| {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        if let Some(ui) = weak.upgrade() {
            ui.set_page("search".into());
            ui.invoke_page_changed("search".into());
        }
        search(Command::Search { query: q, include_labs: false });
    });

    let weak = ui.as_weak();
    ui.global::<MyStatus>().on_set(move |index, text| {
        let status = Status::ALL.get(index.max(0) as usize).copied().unwrap_or(Status::Active);
        send(Command::SetStatus { status, description: text.to_string() });
        if let Some(ui) = weak.upgrade() {
            toast(&ui, "Setting your status…");
        }
    });

    let weak = ui.as_weak();
    ui.global::<MyStatus>().on_save_preset(move |index, text| {
        let status = Status::ALL.get(index.max(0) as usize).copied().unwrap_or(Status::Active);
        with_state(|st| {
            let mut s = st.settings.lock().unwrap();
            let preset = StatusPreset { status: status.api_name().into(), description: text.trim().to_string() };
            if !s.status_presets.contains(&preset) {
                s.status_presets.push(preset);
            }
            save_settings(&s);
        });
        if let Some(ui) = weak.upgrade() {
            show_presets(&ui);
        }
    });
    let weak = ui.as_weak();
    ui.global::<MyStatus>().on_apply_preset(move |i| {
        let preset = with_state(|st| st.settings.lock().unwrap().status_presets.get(i.max(0) as usize).cloned()).flatten();
        if let (Some(p), Some(ui)) = (preset, weak.upgrade()) {
            let status = Status::from_api(&p.status).unwrap_or(Status::Active);
            ui.global::<MyStatus>().set_index(Status::ALL.iter().position(|s| *s == status).unwrap_or(1) as i32);
            ui.global::<MyStatus>().set_text(p.description.clone().into());
            send(Command::SetStatus { status, description: p.description });
            toast(&ui, "Setting your status…");
        }
    });
    let weak = ui.as_weak();
    ui.global::<MyStatus>().on_remove_preset(move |i| {
        with_state(|st| {
            let mut s = st.settings.lock().unwrap();
            if (i as usize) < s.status_presets.len() {
                s.status_presets.remove(i as usize);
                save_settings(&s);
            }
        });
        if let Some(ui) = weak.upgrade() {
            show_presets(&ui);
        }
    });

    let weak = ui.as_weak();
    ui.on_friend_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let person = with_state(|st| {
            if i < 0 {
                st.me.as_ref().map(|m| (m.id.clone(), m.display_name.clone()))
            } else {
                st.friends.get(i as usize).map(|v| (v.friend.user.id.clone(), v.friend.user.display_name.clone()))
            }
        })
        .flatten();
        if let Some((id, name)) = person {
            crate::details_ui::open(&ui, crate::details_ui::Nav::Person { id, name }, false);
        }
    });
    let weak = ui.as_weak();
    ui.on_friends_list_options_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        with_state(|st| {
            let mut s = st.settings.lock().unwrap();
            s.friends_list.favorite_groups = ui.get_friends_group_favorites();
            s.friends_list.by_status = ui.get_friends_group_by_status();
            s.friends_list.show_offline = ui.get_friends_show_offline();
            s.friends_list.show_elsewhere = ui.get_friends_show_elsewhere();
            save_settings(&s);
        });
        show_friends(&ui);
    });
    let weak = ui.as_weak();
    ui.on_friends_toggle_section(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        with_state(|st| {
            let mut s = st.settings.lock().unwrap();
            let collapsed = &mut s.friends_list.collapsed;
            match collapsed.iter().position(|k| k == key.as_str()) {
                Some(i) => {
                    collapsed.remove(i);
                }
                None => collapsed.push(key.to_string()),
            }
            save_settings(&s);
        });
        show_friends(&ui);
    });

    ui.on_refresh_favorites(|| send(Command::LoadFavorites));
    ui.on_refresh_avatars(|| {
        send(Command::LoadMyAvatars);
        send(Command::LoadFavorites);
    });
    ui.on_refresh_groups(|| send(Command::LoadMyGroups));
    let weak = ui.as_weak();
    ui.on_group_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let g = with_state(|st| st.my_groups.get(i.max(0) as usize).map(|g| (g.group_id.clone(), g.name.clone()))).flatten();
        if let Some((id, name)) = g {
            crate::details_ui::open(&ui, crate::details_ui::Nav::Group { id, name }, false);
        }
    });
    ui.on_save_message(|kind, slot, text| {
        let kind = if kind == 1 { MessageKind::Request } else { MessageKind::Invite };
        send(Command::SetSavedMessage { kind, slot: slot.max(0) as u32, text: text.to_string() });
    });

    let weak = ui.as_weak();
    ui.on_export_data(move || {
        let Some(ui) = weak.upgrade() else { return };
        match export_now() {
            Ok(dir) => toast(&ui, &format!("Exported to {}", dir.display())),
            Err(e) => toast(&ui, &format!("Export failed: {e}")),
        }
    });
    ui.on_open_exports(|| {
        if let Some(dir) = vrclc_core::export::export_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
        }
    });
    ui.on_count_fav_ids(|kind, text| vrclc_core::export::ids_in(&text, if kind == 1 { "avtr_" } else { "wrld_" }).len() as i32);
    ui.on_import_favorites(|kind, text| {
        let (kind, prefix) = if kind == 1 { (FavoriteKind::Avatar, "avtr_") } else { (FavoriteKind::World, "wrld_") };
        let ids = vrclc_core::export::ids_in(&text, prefix);
        if !ids.is_empty() {
            send(Command::ImportFavorites { kind, ids });
        }
    });
    // The bell's list: same actions as the Notifications page's buttons.
    let notice = |column: i32| {
        let weak = ui.as_weak();
        move |i: i32| {
            let Some(ui) = weak.upgrade() else { return };
            if let Some(Some(id)) = with_state(|st| st.notice_ids.get(i.max(0) as usize).cloned()) {
                crate::pages_ui::notification_action(&ui, &id, column);
            }
        }
    };
    ui.on_accept_notice(notice(5));
    ui.on_read_notice(notice(7));
    ui.on_dismiss_notice(notice(8));
    let weak = ui.as_weak();
    ui.on_read_all_notices(move || {
        if let Some(ui) = weak.upgrade() {
            crate::pages_ui::mark_all_notifications_read(&ui);
        }
    });
}

/// Goes to an instance: a self-invite while VRChat runs, otherwise starts VRChat there.
pub(crate) fn join_location(ui: &MainWindow, location: String) {
    if vrchat_running() {
        send(Command::InviteMyself { location });
    } else {
        match vrclc_core::launch::launch_vrchat(Some(&location)) {
            Ok(()) => toast(ui, "Starting VRChat in that instance…"),
            Err(e) => {
                vrclc_core::applog::warn(&format!("launching VRChat into {location}: {e}"));
                toast(ui, &format!("Couldn't start VRChat: {e}"));
            }
        }
    }
}





/// The favorite groups of one kind, in VRChat's order.
pub(crate) fn fav_groups(favs: &FavoritesView, kind: FavoriteKind) -> Vec<&vrclc_core::api::FavoriteGroup> {
    favs.groups.iter().filter(|g| g.kind == kind.api_name()).collect()
}

pub(crate) fn fav_group_title(g: &vrclc_core::api::FavoriteGroup) -> String {
    if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() }
}

/// The local-favorites name for a kind ("friend", "world", "avatar").
pub(crate) fn local_kind(kind: FavoriteKind) -> &'static str {
    match kind {
        FavoriteKind::Friend => "friend",
        FavoriteKind::World => "world",
        FavoriteKind::Avatar => "avatar",
    }
}

/// The favorite picker's choices and which one is current, for `thing_id`, whose VRChat
/// favorite group is `current` (a group's tag), if any: "Not a favorite", VRChat's groups
/// with their counts, then the groups kept on this computer, ticked when it's in them
/// (UI-PAGE-FAV-02).
pub(crate) fn fav_choices(st: &UiState, kind: FavoriteKind, current: Option<&str>, thing_id: &str) -> (ModelRc<SharedString>, i32) {
    let favs = &st.favorites;
    let groups = fav_groups(favs, kind);
    let count = |name: &str| match kind {
        FavoriteKind::Friend => favs.friends.iter().filter(|f| f.tags.iter().any(|t| t == name)).count(),
        FavoriteKind::World => favs.worlds.iter().filter(|w| w.favorite_group == name).count(),
        FavoriteKind::Avatar => favs.avatars.iter().filter(|a| a.favorite_group == name).count(),
    };
    let mut options: Vec<SharedString> = vec!["Not a favorite".into()];
    options.extend(groups.iter().map(|g| SharedString::from(format!("{} ({})", fav_group_title(g), count(&g.name)))));
    if let Some(h) = st.history.as_ref() {
        let inside = h.local_groups_with(thing_id).unwrap_or_default();
        for l in h.local_groups(local_kind(kind)).unwrap_or_default() {
            let n = h.local_favorites(l.id).map(|v| v.len()).unwrap_or(0);
            let tick = if inside.contains(&l.id) { "✓ " } else { "" };
            options.push(format!("{tick}Local: {} ({n})", l.name).into());
        }
    }
    let index = current.and_then(|c| groups.iter().position(|g| g.name == c)).map(|i| i as i32 + 1).unwrap_or(0);
    (ModelRc::new(VecModel::from(options)), index)
}

/// Acts on the picker's choice `index` for a thing: a VRChat group (or 0, "Not a
/// favorite") gives the command to send; a local group adds it there, or takes it out if
/// it's already in it, and gives nothing to send.
pub(crate) fn pick_favorite(st: &mut UiState, kind: FavoriteKind, thing: (&str, &str, &str, &str), index: i32) -> Option<Command> {
    let (thing_id, name, detail, picture) = thing;
    let vr = fav_groups(&st.favorites, kind).iter().map(|g| g.name.clone()).collect::<Vec<_>>();
    let i = index.max(0) as usize;
    if i <= vr.len() {
        return Some(Command::SetFavoriteGroup { kind, thing_id: thing_id.to_string(), group: if i == 0 { None } else { Some(vr[i - 1].clone()) } });
    }
    let h = st.history.as_mut()?;
    let local = h.local_groups(local_kind(kind)).ok()?.get(i - 1 - vr.len()).cloned()?;
    if h.local_groups_with(thing_id).unwrap_or_default().contains(&local.id) {
        let _ = h.remove_local_favorite(local.id, thing_id);
    } else {
        let fav = vrclc_core::local_data::LocalFavorite { group_id: local.id, thing_id: thing_id.into(), name: name.into(), detail: detail.into(), picture: picture.into(), added: None };
        let _ = h.add_local_favorite(&fav, chrono::Local::now().naive_local());
    }
    None
}

fn group_name(favs: &FavoritesView, tag: &str) -> String {
    favs.groups
        .iter()
        .find(|g| g.name == tag)
        .map(|g| if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() })
        .unwrap_or_else(|| tag.to_string())
}


/// Writes friends, favorites, avatars and notes into a new folder under Documents/VRC-LC.
fn export_now() -> std::io::Result<std::path::PathBuf> {
    use vrclc_core::export::{csv, discord_name_in, export_dir, write_export};
    let base = export_dir().ok_or_else(|| std::io::Error::other("no home folder"))?;
    let files = with_state(|st| {
        let notes: std::collections::HashMap<String, String> = st.history.as_ref().and_then(|h| h.all_notes().ok()).unwrap_or_default().into_iter().collect();
        let since = st.history.as_ref().and_then(|h| h.friends_first_seen().ok()).unwrap_or_default();
        let friends: Vec<Vec<String>> = st
            .friends
            .iter()
            .map(|v| {
                let u = &v.friend.user;
                vec![
                    u.display_name.clone(),
                    u.id.clone(),
                    u.trust_rank().to_string(),
                    since.get(&u.id).cloned().unwrap_or_default(),
                    discord_name_in(&u.bio).unwrap_or_default(),
                    notes.get(&u.id).cloned().unwrap_or_default(),
                ]
            })
            .collect();
        let fav_worlds: Vec<Vec<String>> = st.favorites.worlds.iter().map(|w| vec![w.name.clone(), w.id.clone(), w.author_name.clone(), group_name(&st.favorites, &w.favorite_group)]).collect();
        let fav_avatars: Vec<Vec<String>> = st.favorites.avatars.iter().map(|a| vec![a.name.clone(), a.id.clone(), a.author_name.clone(), group_name(&st.favorites, &a.favorite_group)]).collect();
        let fav_friends: Vec<Vec<String>> = st
            .favorites
            .friends
            .iter()
            .map(|f| {
                let name = st.friends.iter().find(|v| v.friend.user.id == f.favorite_id).map(|v| v.friend.user.display_name.clone()).unwrap_or_default();
                vec![name, f.favorite_id.clone(), f.tags.first().map(|t| group_name(&st.favorites, t)).unwrap_or_default()]
            })
            .collect();
        let avatars: Vec<Vec<String>> = st.my_avatars.iter().map(|a| vec![a.name.clone(), a.id.clone(), a.release_status.clone()]).collect();
        let note_rows: Vec<Vec<String>> = notes.iter().map(|(id, n)| {
            let name = st.friends.iter().find(|v| &v.friend.user.id == id).map(|v| v.friend.user.display_name.clone()).unwrap_or_default();
            vec![name, id.clone(), n.clone()]
        }).collect();
        let json = serde_json::json!({
            "exportedBy": format!("VRC-LC {}", env!("CARGO_PKG_VERSION")),
            "exportedAt": Local::now().to_rfc3339(),
            "friends": friends.iter().map(|r| serde_json::json!({"name": r[0], "id": r[1], "trustRank": r[2], "friendsSince": r[3], "discord": r[4], "note": r[5]})).collect::<Vec<_>>(),
            "favoriteFriends": fav_friends.iter().map(|r| serde_json::json!({"name": r[0], "id": r[1], "group": r[2]})).collect::<Vec<_>>(),
            "favoriteWorlds": fav_worlds.iter().map(|r| serde_json::json!({"name": r[0], "id": r[1], "author": r[2], "group": r[3]})).collect::<Vec<_>>(),
            "favoriteAvatars": fav_avatars.iter().map(|r| serde_json::json!({"name": r[0], "id": r[1], "author": r[2], "group": r[3]})).collect::<Vec<_>>(),
            "avatars": avatars.iter().map(|r| serde_json::json!({"name": r[0], "id": r[1], "releaseStatus": r[2]})).collect::<Vec<_>>(),
        });
        vec![
            ("friends.csv", csv(&["Name", "User ID", "Trust rank", "Friends since", "Discord", "Your note"], &friends)),
            ("favorite-friends.csv", csv(&["Name", "User ID", "Group"], &fav_friends)),
            ("favorite-worlds.csv", csv(&["Name", "World ID", "Author", "Group"], &fav_worlds)),
            ("favorite-avatars.csv", csv(&["Name", "Avatar ID", "Author", "Group"], &fav_avatars)),
            ("my-avatars.csv", csv(&["Name", "Avatar ID", "Release status"], &avatars)),
            ("notes.csv", csv(&["Name", "User ID", "Note"], &note_rows)),
            ("everything.json", serde_json::to_string_pretty(&json).unwrap_or_default()),
        ]
    })
    .unwrap_or_default();
    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    write_export(&base, &stamp, &files.iter().map(|(n, c)| (*n, c.clone())).collect::<Vec<_>>())
}


/// The slot for the message picked in a profile's dropdown (0 means none).
pub(crate) fn picked_slot(kind: MessageKind, picked: i32) -> Option<u32> {
    if picked <= 0 {
        return None;
    }
    with_state(|st| {
        let list = if kind == MessageKind::Invite { &st.invite_messages } else { &st.request_messages };
        list.get(picked as usize - 1).map(|m| m.slot)
    })
    .flatten()
}

fn save_settings(s: &Settings) {
    if let Some(path) = Settings::default_path() {
        if let Err(e) = s.save(&path) {
            eprintln!("Couldn't save settings to {}: {e}", path.display());
        }
    }
}

/// Shows a short message in the status bar for a few seconds.
pub fn toast(ui: &MainWindow, text: &str) {
    ui.set_toast(text.into());
    let weak = ui.as_weak();
    with_state(|st| {
        st.toast_timer.start(slint::TimerMode::SingleShot, TOAST_TIME, move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast(SharedString::new());
            }
        });
    });
}






/// Where "Join" would take you for this person, if anywhere.
pub(crate) fn joinable_location(p: &ProfileSubject) -> Option<String> {
    let location = match &p.presence {
        Some(Presence::InGame { location }) => location.clone(),
        Some(_) => return None,
        None => p.user.location.clone(),
    };
    Location::parse(&location).map(|l| l.raw)
}











/// Passes a friend change to the VR overlay's feed (the Feed page reads the history).
fn push_feed(time: NaiveDateTime, text: String) {
    crate::overlay_ui::feed(time.format("%H:%M").to_string(), text);
}






/// Sends a people/world or group search, remembering it as the current one.
pub(crate) fn search(cmd: Command) {
    let query = match &cmd {
        Command::Search { query, .. } | Command::SearchGroups { query } => query.trim().to_string(),
        _ => return send(cmd),
    };
    with_state(|st| st.search_query = query);
    send(cmd);
}

fn is_current_search(query: &str) -> bool {
    with_state(|st| st.search_query == query.trim()).unwrap_or(true)
}



/// Opens a video link from the status bar or Game Log: straight away when Settings says
/// so, otherwise after showing the link and asking.
pub(crate) fn open_video(ui: &MainWindow, url: &str) {
    let url = url.trim().to_string();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    if ui.get_open_videos_directly() {
        open_in_browser(&url);
    } else {
        let shown = url.clone();
        crate::details_ui::ask(ui, "Open this video link?", &shown, "Open in browser", move |_| open_in_browser(&url));
    }
}

/// Opens a web link from a profile in the default browser.
pub(crate) fn open_in_browser(link: &str) {
    let link = link.trim();
    if !(link.starts_with("https://") || link.starts_with("http://")) {
        return;
    }
    match std::process::Command::new("xdg-open").arg(link).spawn() {
        // Reap it when it exits, without waiting here.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => vrclc_core::applog::warn(&format!("couldn't open a link: {e}")),
    }
}
