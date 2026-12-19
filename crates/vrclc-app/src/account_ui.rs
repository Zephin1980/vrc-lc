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
    Avatar, CurrentUser, FavoriteKind, GroupMember, LimitedUser, LimitedWorld, MessageKind, MyGroup, SavedMessage, Status,
    TwoFactorMethod, World,
};
use vrclc_core::friend_history::{FriendLogEntry, FriendLogKind};
use vrclc_core::friends::{Friend, FriendChange, Presence};
use vrclc_core::friends_list::{self, FavoriteGroupInfo};
use vrclc_core::images::{PictureRequest, PictureResult};
use vrclc_core::notify::notices_for;
use vrclc_core::pipeline::Notification;
use vrclc_core::process::vrchat_running;
use vrclc_core::secrets::SecretStore;
use vrclc_core::settings::StatusPreset;
use vrclc_core::{History, Location, Settings};

use crate::lists::{self, ICON_PX, Item, Lists, Target, picture_key};
use crate::{Details, MyStatus, EventRow, FriendRow, MainWindow, MessageRow, NoticeRow, RichRow};

/// How many friends one favorite group holds (VRChat's limit; shown as "used/total").
const FRIEND_GROUP_LIMIT: usize = 150;

/// How many feed and log rows to keep on screen.
const MAX_FEED: usize = 500;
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
    /// Newest first.
    pub(crate) feed: Vec<EventRow>,
    /// Newest first.
    pub(crate) friend_log: Vec<EventRow>,
    pub(crate) toast_timer: Timer,
    /// Loaded pictures, by `picture_key`.
    pub(crate) pictures: HashMap<String, slint::Image>,
    /// The friends list as shown, updated in place when pictures arrive.
    pub(crate) friend_rows: Rc<VecModel<FriendRow>>,
    /// Which friend rows show which icon URL.
    pub(crate) icon_rows: HashMap<String, Vec<usize>>,
    /// The picture lists on the Search, Favorites, Avatars and Groups tabs.
    pub(crate) lists: Lists,
    /// The avatar the details popup shows.
    pub(crate) avatar: Option<Avatar>,
    /// The picture the viewer is showing (or waiting for), at full size.
    pub(crate) viewer_url: Option<String>,
    /// Folded sections of the Favorites and Avatars lists, as "list/key".
    pub(crate) collapsed: std::collections::HashSet<String>,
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
        feed: Vec::new(),
        friend_log: Vec::new(),
        toast_timer: Timer::default(),
        pictures: HashMap::new(),
        friend_rows: Rc::new(VecModel::default()),
        icon_rows: HashMap::new(),
        lists: Lists::default(),
        viewer_url: None,
        avatar: None,
        collapsed: Default::default(),
        json: HashMap::new(),
        represented: HashMap::new(),
        user_tabs: HashMap::new(),
        world_sizes: HashMap::new(),
        world_briefs: HashMap::new(),
        group_names: HashMap::new(),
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
    load_saved(ui);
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

/// Your current world's name from the game log; redraws the ME row when it changes.
pub(crate) fn set_my_world(ui: &MainWindow, name: Option<String>) {
    let changed = with_state(|st| {
        let changed = st.my_world != name;
        st.my_world = name;
        changed
    });
    if changed == Some(true) {
        show_friends(ui);
    }
}

/// Your user ID, your friends' IDs and the notification settings, for game-log alerts.
pub(crate) fn friends_for_alerts() -> Option<(String, std::collections::HashSet<String>, vrclc_core::settings::NotificationSettings)> {
    with_state(|st| {
        let me = st.me.as_ref()?.id.clone();
        let friends = st.friends.iter().map(|f| f.friend.user.id.clone()).collect();
        Some((me, friends, st.settings.lock().unwrap().notifications.clone()))
    })
    .flatten()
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
    ui.on_search(|q, include_labs| send(Command::Search { query: q.to_string(), include_labs }));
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
        send(Command::Search { query: q, include_labs: false });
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
    let weak = ui.as_weak();
    ui.on_list_clicked(move |list, row| {
        let Some(ui) = weak.upgrade() else { return };
        match with_state(|st| st.lists.target(&list, row.max(0) as usize)).flatten() {
            Some(Target::Person { id, name }) => crate::details_ui::open(&ui, crate::details_ui::Nav::Person { id, name }, false),
            Some(Target::World(id)) => crate::details_ui::open(&ui, crate::details_ui::Nav::World { name: String::new(), id }, false),
            Some(Target::Avatar(id)) => crate::details_ui::open(&ui, crate::details_ui::Nav::Avatar { name: String::new(), id }, false),
            Some(Target::Group(i)) => ui.invoke_group_clicked(i as i32),
            _ => {}
        }
    });
    ui.on_list_action(|list, row| {
        // The only row buttons are "Use" on avatars.
        if let Some(Some(Target::Avatar(id))) = with_state(|st| st.lists.target(&list, row.max(0) as usize)) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    let weak = ui.as_weak();
    ui.on_list_toggle(move |list, key| {
        let Some(ui) = weak.upgrade() else { return };
        with_state(|st| {
            let k = format!("{list}/{key}");
            if !st.collapsed.remove(&k) {
                st.collapsed.insert(k);
            }
        });
        show_favorites(&ui);
        show_avatars(&ui);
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

/// The favorite picker's choices ("Not a favorite", then each group with its count) and
/// which one is current, for something in group `current` (a group's tag), if any.
pub(crate) fn fav_choices(favs: &FavoritesView, kind: FavoriteKind, current: Option<&str>) -> (ModelRc<SharedString>, i32) {
    let groups = fav_groups(favs, kind);
    let count = |name: &str| match kind {
        FavoriteKind::Friend => favs.friends.iter().filter(|f| f.tags.iter().any(|t| t == name)).count(),
        FavoriteKind::World => favs.worlds.iter().filter(|w| w.favorite_group == name).count(),
        FavoriteKind::Avatar => favs.avatars.iter().filter(|a| a.favorite_group == name).count(),
    };
    let mut options: Vec<SharedString> = vec!["Not a favorite".into()];
    options.extend(groups.iter().map(|g| SharedString::from(format!("{} ({})", fav_group_title(g), count(&g.name)))));
    let index = current.and_then(|c| groups.iter().position(|g| g.name == c)).map(|i| i as i32 + 1).unwrap_or(0);
    (ModelRc::new(VecModel::from(options)), index)
}

/// The group tag for the picker's choice `index` (0 is "Not a favorite").
pub(crate) fn picked_group(favs: &FavoritesView, kind: FavoriteKind, index: i32) -> Option<String> {
    if index <= 0 {
        return None;
    }
    fav_groups(favs, kind).get(index as usize - 1).map(|g| g.name.clone())
}


pub(crate) fn performance_words(rating: &str) -> &str {
    match rating {
        "VeryPoor" => "Very Poor",
        other => other,
    }
}

/// "Mar 4, 2021" from an ISO 8601 time; `None` for empty or "none".
pub(crate) fn short_date(iso: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
}

/// Sets a picture list and asks for the pictures it's missing.
pub(crate) fn set_list(name: &'static str, items: Vec<Item>) -> ModelRc<RichRow> {
    let (model, wanted) = with_state(|st| st.lists.set(name, items, &st.pictures)).unwrap_or_default();
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
    model
}

pub(crate) fn person_item(id: &str, name: &str, detail: String, status: &str, picture_url: &str) -> Item {
    Item {
        row: RichRow { title: name.into(), detail: detail.into(), round: true, status: status.into(), initial: lists::initial(name), ..Default::default() },
        target: Target::Person { id: id.to_string(), name: name.to_string() },
        picture_url: picture_url.to_string(),
    }
}

fn thing_item(title: &str, detail: String, picture_url: &str, target: Target, action: &str) -> Item {
    Item {
        row: RichRow { title: title.into(), detail: detail.into(), action: action.into(), ..Default::default() },
        target,
        picture_url: picture_url.to_string(),
    }
}

/// Items grouped under one header per favorite group, folded ones left out.
fn grouped(list: &str, collapsed: &std::collections::HashSet<String>, sections: Vec<(String, String, Vec<Item>)>) -> Vec<Item> {
    let mut out = Vec::new();
    for (key, title, items) in sections {
        let folded = collapsed.contains(&format!("{list}/{key}"));
        out.push(Item::header(&key, &title, items.len(), folded));
        if !folded {
            out.extend(items);
        }
    }
    out
}

pub(crate) fn show_avatars(ui: &MainWindow) {
    let Some((mine, favs, counts)) = with_state(|st| {
        let mine: Vec<Item> = st
            .my_avatars
            .iter()
            .map(|a| thing_item(&a.name, (if a.release_status == "public" { "Public" } else { "Private" }).to_string(), &a.thumbnail_image_url, Target::Avatar(a.id.clone()), "Use"))
            .collect();
        let sections: Vec<(String, String, Vec<Item>)> = fav_groups(&st.favorites, FavoriteKind::Avatar)
            .into_iter()
            .map(|g| {
                let items = st
                    .favorites
                    .avatars
                    .iter()
                    .filter(|a| a.favorite_group == g.name)
                    .map(|a| thing_item(&a.name, format!("by {}", a.author_name), &a.thumbnail_image_url, Target::Avatar(a.id.clone()), "Use"))
                    .collect();
                (g.name.clone(), fav_group_title(g), items)
            })
            .collect();
        let counts = (st.my_avatars.len(), st.favorites.avatars.len());
        (mine, grouped("fav-avatars", &st.collapsed, sections), counts)
    }) else {
        return;
    };
    ui.set_my_avatars(set_list("my-avatars", mine));
    ui.set_fav_avatars(set_list("fav-avatars", favs));
    ui.set_my_avatars_title(format!("Your avatars ({})", counts.0).into());
    ui.set_fav_avatars_title(format!("Favorite avatars ({})", counts.1).into());
}


/// 48210 as "48,210".
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(crate) fn member_items(list: &[GroupMember], what: &str) -> Vec<Item> {
    list.iter()
        .map(|m| {
            let detail = match short_date(&m.since) {
                Some(d) => format!("{what} {d}"),
                None => String::new(),
            };
            person_item(&m.user_id, &m.display_name, detail, "", &m.picture_url)
        })
        .collect()
}


fn group_name(favs: &FavoritesView, tag: &str) -> String {
    favs.groups
        .iter()
        .find(|g| g.name == tag)
        .map(|g| if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() })
        .unwrap_or_else(|| tag.to_string())
}

pub(crate) fn show_favorites(ui: &MainWindow) {
    let Some((friends, worlds, counts)) = with_state(|st| {
        let favs = &st.favorites;
        let friend_sections = fav_groups(favs, FavoriteKind::Friend)
            .into_iter()
            .map(|g| {
                let mut items: Vec<(u8, Item)> = favs
                    .friends
                    .iter()
                    .filter(|f| f.tags.contains(&g.name))
                    .map(|f| {
                        let view = st.friends.iter().find(|v| v.friend.user.id == f.favorite_id);
                        match view {
                            Some(v) => {
                                let u = &v.friend.user;
                                let (place, status, rank) = match &v.friend.presence {
                                    Presence::InGame { location } => (place_text(location, v.world_name.as_deref()), u.status.as_str(), 0),
                                    Presence::Website => (u.platform_name().to_string(), u.status.as_str(), 1),
                                    Presence::Offline => ("Offline".to_string(), "offline", 2),
                                };
                                (rank, person_item(&u.id, &u.display_name, place, status, u.icon_url()))
                            }
                            None => (3, person_item(&f.favorite_id, "Not on your friends list", String::new(), "", "")),
                        }
                    })
                    .collect();
                // In VRChat first, then elsewhere, then offline; by name within each.
                items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.row.title.to_lowercase().cmp(&b.1.row.title.to_lowercase())));
                (g.name.clone(), fav_group_title(g), items.into_iter().map(|(_, i)| i).collect())
            })
            .collect();
        let world_sections = fav_groups(favs, FavoriteKind::World)
            .into_iter()
            .map(|g| {
                let items = favs
                    .worlds
                    .iter()
                    .filter(|w| w.favorite_group == g.name)
                    .map(|w| thing_item(&w.name, format!("by {} · {} people now", w.author_name, w.occupants), &w.thumbnail_image_url, Target::World(w.id.clone()), ""))
                    .collect();
                (g.name.clone(), fav_group_title(g), items)
            })
            .collect();
        let counts = (favs.friends.len(), favs.worlds.len());
        (grouped("fav-friends", &st.collapsed, friend_sections), grouped("fav-worlds", &st.collapsed, world_sections), counts)
    }) else {
        return;
    };
    ui.set_fav_friends(set_list("fav-friends", friends));
    ui.set_fav_worlds(set_list("fav-worlds", worlds));
    ui.set_fav_friends_title(format!("Friends ({})", counts.0).into());
    ui.set_fav_worlds_title(format!("Worlds ({})", counts.1).into());
    show_avatars(ui);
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

/// "45 min", "3 h 20 min", "26 h".
pub(crate) fn duration_words(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{m} min"),
        m if m < 24 * 60 && m % 60 != 0 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{} h", m / 60),
    }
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

fn method_label(m: TwoFactorMethod) -> &'static str {
    match m {
        TwoFactorMethod::Totp => "Authenticator app",
        TwoFactorMethod::EmailOtp => "Code sent by email",
        TwoFactorMethod::RecoveryCode => "Recovery code",
    }
}

fn apply(ui: &MainWindow, update: Update) {
    // Pages showing friends, favorites, notifications… follow along.
    let touches_pages = matches!(
        update,
        Update::Friends(_)
            | Update::FriendChange { .. }
            | Update::FriendLog(_)
            | Update::Favorites(_)
            | Update::Notifications(_)
            | Update::Notification(_)
            | Update::MyAvatars(_)
            | Update::SearchResults { .. }
            | Update::Me(_)
            | Update::Picture(_)
            | Update::WorldInfo(_)
            | Update::WorldSizes { .. }
    );
    if let Update::Notifications(list) = &update {
        crate::pages_ui::store_notifications(list);
    }
    if let Update::Notification(n) = &update {
        crate::pages_ui::store_notifications(std::slice::from_ref(n));
        crate::shell_ui::mark_new(ui, "notifications");
    }
    // Menu dots for pages with something new (item 11).
    match &update {
        Update::FriendChange { .. } => crate::shell_ui::mark_new(ui, "feed"),
        Update::FriendLog(list) if !list.is_empty() => crate::shell_ui::mark_new(ui, "social-log"),
        _ => {}
    }
    apply_update(ui, update);
    if touches_pages {
        crate::pages_ui::refresh_soon(ui);
    }
}

fn apply_update(ui: &MainWindow, update: Update) {
    match update {
        Update::Busy(text) => {
            if ui.get_account_state() == 2 {
                toast(ui, &text);
            } else {
                ui.set_account_busy_text(text.into());
                ui.set_account_state(3);
            }
        }
        Update::SignedOut { message } => {
            ui.set_account_state(0);
            ui.set_account_message(message.unwrap_or_default().into());
            ui.set_friends_summary("Sign in under Settings > Account to see your friends.".into());
            // Signing in happens on the Account page.
            ui.set_menu_settings_open(true);
            ui.set_page("account".into());
            ui.set_notices(ModelRc::default());
            with_state(|st| {
                st.me = None;
                st.notices.clear();
                st.profile = None;
                st.world = None;
                st.avatar = None;
            });
            ui.global::<Details>().set_kind(0);
        }
        Update::NeedsTwoFactor { mut methods, message } => {
            // Offer the usual methods first; recovery codes last.
            methods.sort_by_key(|m| matches!(m, TwoFactorMethod::RecoveryCode));
            let labels: Vec<SharedString> = methods.iter().map(|m| method_label(*m).into()).collect();
            with_state(|st| st.two_factor_methods = methods);
            ui.set_two_factor_options(ModelRc::new(VecModel::from(labels)));
            ui.set_account_state(1);
            ui.set_account_message(message.unwrap_or_default().into());
            ui.set_menu_settings_open(true);
            ui.set_page("account".into());
        }
        Update::SignedIn { user, storage } => {
            ui.set_account_state(2);
            ui.set_account_message(SharedString::new());
            ui.set_signed_in_name(user.display_name.clone().into());
            ui.set_sign_in_storage(storage.into());
            show_me(ui, &user);
            with_state(|st| st.me = Some(user));
            show_friends(ui);
            send(Command::LoadNotifications);
            send(Command::LoadFavorites);
            send(Command::LoadMyAvatars);
            send(Command::LoadMyGroups);
            send(Command::LoadSavedMessages);
        }
        Update::Me(user) => {
            show_me(ui, &user);
            // An open profile of yourself shows the new status straight away (UI-OWN-02).
            let own_open = with_state(|st| match st.profile.as_mut().filter(|p| p.user.id == user.id) {
                Some(p) => {
                    p.user.status = user.status.clone();
                    p.user.status_description = user.status_description.clone();
                    true
                }
                None => false,
            })
            .unwrap_or(false);
            with_state(|st| st.me = Some(user));
            show_friends(ui);
            if own_open {
                crate::details_ui::refresh(ui);
            }
        }
        Update::Done(text) => toast(ui, &text),
        Update::Friends(list) => {
            with_state(|st| {
                // Keep an open friend profile in step with the list.
                if let Some(p) = st.profile.as_mut().filter(|p| p.is_friend) {
                    if let Some(v) = list.iter().find(|v| v.friend.user.id == p.user.id) {
                        p.user.refresh_from(&v.friend.user);
                        p.presence = Some(v.friend.presence.clone());
                        p.world_name = v.world_name.clone();
                    }
                }
                st.friends = list;
            });
            show_friends(ui);
            crate::details_ui::refresh(ui);
        }
        Update::Picture(result) => show_picture(ui, result),
        Update::Health(h) => crate::shell_ui::set_health(h),
        Update::FriendChange { time, change } => push_feed(ui, time, describe_change(&change)),
        Update::Notification(n) => {
            push_feed(ui, Local::now().naive_local(), describe_notification(&n));
            send(Command::LoadNotifications);
        }
        Update::Notifications(list) => {
            with_state(|st| st.notices = list);
            show_notices(ui);
        }
        Update::SearchResults { query, users, worlds } => {
            let friends: std::collections::HashSet<String> = with_state(|st| st.friends.iter().map(|v| v.friend.user.id.clone()).collect()).unwrap_or_default();
            let people: Vec<Item> = users
                .iter()
                .map(|u| {
                    let mut detail = u.trust_rank().to_string();
                    if friends.contains(&u.id) || u.is_friend {
                        detail.push_str(" · Friend");
                    }
                    if !u.status_description.is_empty() {
                        detail.push_str(&format!(" · {}", u.status_description));
                    }
                    person_item(&u.id, &u.display_name, detail, "", u.icon_url())
                })
                .collect();
            let my_name = with_state(|st| st.me.as_ref().map(|m| m.display_name.clone())).flatten().unwrap_or_default();
            let world_items: Vec<Item> = worlds
                .iter()
                .map(|w| {
                    let mine = !my_name.is_empty() && w.author_name == my_name;
                    let labs = if w.is_labs() { "Labs · " } else { "" };
                    let detail = match (mine, w.release_status.as_str()) {
                        (true, "private") => format!("Yours · Private · {labs}{} people now", w.occupants),
                        (true, _) => format!("Yours · Public · {labs}{} people now · capacity {}", w.occupants, w.capacity),
                        _ => format!("by {} · {labs}{} people now · capacity {}", w.author_name, w.occupants, w.capacity),
                    };
                    thing_item(&w.name, detail, &w.thumbnail_image_url, Target::World(w.id.clone()), "")
                })
                .collect();
            toast(ui, &format!("{} people and {} worlds match \"{query}\"", users.len(), worlds.len()));
            with_state(|st| {
                st.people = users;
                st.worlds = worlds;
            });
            ui.global::<crate::Pages>().set_search_scroll(0.0);
            ui.set_people(set_list("search-people", people));
            ui.set_worlds(set_list("search-worlds", world_items));
        }
        Update::WorldInfo(world) => {
            with_state(|st| {
                st.world_briefs.insert(world.id.clone(), (*world).clone());
                if st.world.as_ref().is_some_and(|w| w.id == world.id) {
                    st.world = Some(*world);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::AvatarInfo(avatar) => {
            with_state(|st| {
                if st.avatar.as_ref().is_some_and(|a| a.id == avatar.id) {
                    st.avatar = Some(*avatar);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::InstanceCreated { location } => join_location(ui, location),
        Update::Json { id, json } => {
            with_state(|st| st.json.insert(id, json));
            crate::details_ui::refresh(ui);
        }
        Update::PublicProfile { user_id, profile } => {
            with_state(|st| st.public_profiles.insert(user_id, *profile));
            crate::details_ui::refresh_soon(ui);
        }
        Update::Represented { user_id, group } => {
            with_state(|st| st.represented.insert(user_id, group));
            crate::details_ui::refresh(ui);
        }
        Update::UserTab { user_id, tab, items } => {
            with_state(|st| st.user_tabs.insert((user_id, crate::details_ui::tab_number(tab)), items));
            crate::details_ui::refresh(ui);
        }
        Update::WorldSizes { world_id, sizes } => {
            with_state(|st| st.world_sizes.insert(world_id, sizes));
            crate::details_ui::refresh(ui);
        }
        Update::WorldBrief(w) => {
            with_state(|st| st.world_briefs.insert(w.id.clone(), *w));
            crate::details_ui::refresh(ui);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::GroupName { group_id, name } => {
            with_state(|st| st.group_names.insert(group_id, name));
            crate::details_ui::refresh(ui);
        }
        Update::GroupResults { groups, .. } => {
            with_state(|st| st.group_results = groups);
            ui.global::<crate::Pages>().set_search_scroll(0.0);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::Moderations(list) => {
            with_state(|st| st.moderations = list);
            crate::pages_ui::refresh_soon(ui);
        }
        Update::UserBrief(u) => {
            with_state(|st| st.user_cache.insert(u.id.clone(), *u));
            crate::pages_ui::refresh_soon(ui);
        }
        Update::MutualCount { user_id, count } => {
            with_state(|st| st.mutual_counts.insert(user_id, count));
            crate::pages_ui::refresh_soon(ui);
        }
        Update::Progress { what, done, total } => crate::pages_ui::progress(ui, &what, done, total),
        Update::AvatarWorn { avatar_id } => crate::pages_ui::avatar_worn(ui, &avatar_id),
        Update::InstanceInfo(info) => {
            with_state(|st| st.instance_infos.insert(info.location.clone(), *info));
            crate::details_ui::refresh(ui);
        }
        Update::Favorites(favs) => {
            with_state(|st| st.favorites = *favs);
            show_favorites(ui);
            show_friends(ui);
            crate::details_ui::refresh(ui);
            crate::details_ui::refresh(ui);
            crate::details_ui::refresh(ui);
        }
        Update::SavedMessages { invite, request } => {
            let options = |list: &[SavedMessage]| {
                let mut v: Vec<SharedString> = vec!["No message".into()];
                v.extend(list.iter().map(|m| SharedString::from(m.message.as_str())));
                ModelRc::new(VecModel::from(v))
            };
            let rows = |list: &[SavedMessage]| {
                let v: Vec<MessageRow> = list
                    .iter()
                    .map(|m| MessageRow {
                        slot: m.slot as i32,
                        text: m.message.clone().into(),
                        can_edit: m.can_be_updated || m.remaining_cooldown_minutes == 0,
                        note: if m.remaining_cooldown_minutes > 0 { format!("in {} min", m.remaining_cooldown_minutes).into() } else { SharedString::new() },
                    })
                    .collect();
                ModelRc::new(VecModel::from(v))
            };
            ui.set_invite_message_options(options(&invite));
            ui.set_request_message_options(options(&request));
            ui.set_invite_messages(rows(&invite));
            ui.set_request_messages(rows(&request));
            with_state(|st| {
                st.invite_messages = invite;
                st.request_messages = request;
            });
        }
        Update::MyGroups(list) => {
            let items: Vec<Item> = list
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let mut detail = format!("{}.{} · {} members", g.short_code, g.discriminator, thousands(g.member_count as u64));
                    if g.is_representing {
                        detail.push_str(" · on your profile");
                    }
                    Item {
                        row: RichRow { title: g.name.clone().into(), detail: detail.into(), round: true, initial: lists::initial(&g.name), ..Default::default() },
                        target: Target::Group(i),
                        picture_url: g.icon_url.clone(),
                    }
                })
                .collect();
            ui.set_groups_tab_title(format!("Groups ({})", list.len()).into());
            with_state(|st| st.my_groups = list);
            ui.set_my_groups(set_list("my-groups", items));
            crate::details_ui::refresh(ui);
        }
        Update::GroupDetail(detail) => {
            with_state(|st| {
                st.more_members = detail.members.len() >= 100;
                st.group = Some(*detail);
            });
            crate::details_ui::refresh(ui);
        }
        Update::GroupMembers { group_id, offset, members } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id && g.members.len() == offset) {
                    st.more_members = members.len() >= 100;
                    g.members.extend(members);
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::MemberRoles { group_id, user_id, role_ids } => crate::group_admin_ui::member_roles(ui, &group_id, &user_id, role_ids),
        Update::GroupBans { group_id, bans } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id) {
                    g.bans = bans;
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::MyAvatars(list) => {
            with_state(|st| st.my_avatars = list);
            show_avatars(ui);
        }
        Update::UserProfile(user) => {
            with_state(|st| {
                if let Some(p) = st.profile.as_mut().filter(|p| p.user.id == user.id) {
                    p.is_friend |= user.is_friend;
                    let mut user = *user;
                    // The user record no longer has the bio; keep the one already shown until
                    // the profile page brings it.
                    if user.bio.is_empty() && user.bio_links.is_empty() {
                        user.bio = std::mem::take(&mut p.user.bio);
                        user.bio_links = std::mem::take(&mut p.user.bio_links);
                    }
                    p.user = user;
                }
            });
            crate::details_ui::refresh(ui);
        }
        Update::FriendLog(entries) => {
            let rows = with_state(|st| {
                for e in entries {
                    st.friend_log.insert(0, log_row(&e));
                }
                st.friend_log.truncate(MAX_FEED);
                st.friend_log.clone()
            })
            .unwrap_or_default();
            ui.set_friend_log(ModelRc::new(VecModel::from(rows)));
        }
        Update::Problem(text) => {
            vrclc_core::applog::warn(&text);
            ui.set_account_message(text.clone().into());
            toast(ui, &text);
        }
    }
}

fn show_me(ui: &MainWindow, me: &CurrentUser) {
    if let Some(status) = Status::from_api(&me.status) {
        ui.global::<MyStatus>().set_index(Status::ALL.iter().position(|s| *s == status).unwrap_or(1) as i32);
    }
    ui.global::<MyStatus>().set_text(me.status_description.clone().into());
}

fn show_presets(ui: &MainWindow) {
    let labels: Vec<SharedString> = with_state(|st| {
        st.settings
            .lock()
            .unwrap()
            .status_presets
            .iter()
            .map(|p| {
                let label = Status::from_api(&p.status).map(Status::label).unwrap_or("Online");
                if p.description.is_empty() { label.into() } else { format!("{label} · {}", p.description).into() }
            })
            .collect()
    })
    .unwrap_or_default();
    ui.global::<MyStatus>().set_presets(ModelRc::new(VecModel::from(labels)));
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


/// The platform someone last played on, in words.
pub(crate) fn platform_words(platform: &str) -> Option<&'static str> {
    match platform {
        "standalonewindows" => Some("PC"),
        "android" => Some("Android or Quest"),
        "ios" => Some("iPhone or iPad"),
        _ => None,
    }
}

/// VRChat's three-letter language tags in words.
pub(crate) fn language_name(code: &str) -> &str {
    match code {
        "eng" => "English",
        "jpn" => "Japanese",
        "kor" => "Korean",
        "zho" => "Chinese",
        "deu" => "German",
        "fra" => "French",
        "spa" => "Spanish",
        "por" => "Portuguese",
        "ita" => "Italian",
        "nld" => "Dutch",
        "rus" => "Russian",
        "ukr" => "Ukrainian",
        "pol" => "Polish",
        "swe" => "Swedish",
        "nor" => "Norwegian",
        "dan" => "Danish",
        "fin" => "Finnish",
        "tur" => "Turkish",
        "ara" => "Arabic",
        "heb" => "Hebrew",
        "tha" => "Thai",
        "vie" => "Vietnamese",
        "ind" => "Indonesian",
        "msa" => "Malay",
        "fil" | "tgl" => "Filipino",
        "hin" => "Hindi",
        "ase" => "American Sign Language",
        "bfi" => "British Sign Language",
        "dse" => "Dutch Sign Language",
        "fsl" => "French Sign Language",
        "jsl" => "Japanese Sign Language",
        "kvk" => "Korean Sign Language",
        other => other,
    }
}

fn describe_notification(n: &Notification) -> String {
    let world = n.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("");
    match n.kind.as_str() {
        "invite" if !world.is_empty() => format!("{} invited you to {world}", n.sender_username),
        "invite" => format!("{} invited you", n.sender_username),
        "requestInvite" => format!("{} asked for an invite", n.sender_username),
        "friendRequest" => format!("{} sent you a friend request", n.sender_username),
        _ if n.is_v2() => n.message.clone(),
        other => format!("{} sent a notification ({other})", n.sender_username),
    }
}

/// Whether a notification still needs looking at (the newer kind say when they're seen).
/// The bell: its count and list are VRChat's unseen notifications that you haven't marked
/// read, answered or deleted here.
pub(crate) fn show_notices(ui: &MainWindow) {
    let Some((rows, ids)) = with_state(|st| {
        let states = st.history.as_ref().and_then(|h| h.notification_states().ok()).unwrap_or_default();
        let open: Vec<&Notification> = st.notices.iter().filter(|n| unseen(n) && states.get(&n.id).is_none_or(|s| s == "new")).collect();
        let rows: Vec<NoticeRow> = open
            .iter()
            .map(|n| NoticeRow { time: notice_time(&n.created_at).into(), text: describe_notification(n).into(), can_accept: n.kind == "friendRequest" })
            .collect();
        let ids: Vec<String> = open.iter().map(|n| n.id.clone()).collect();
        st.notice_ids = ids.clone();
        (rows, ids)
    }) else {
        return;
    };
    ui.set_unread(ids.len() as i32);
    ui.set_notices(ModelRc::new(VecModel::from(rows)));
}

fn unseen(n: &Notification) -> bool {
    !n.is_v2() || !n.details.get("seen").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// "21:05" or "Nov 3" from an API timestamp such as `2026-11-03T21:05:00.000Z`.
fn notice_time(created_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|t| day_time(t.with_timezone(&Local).naive_local()))
        .unwrap_or_default()
}

/// Shows the activity feed and friendship log saved by earlier runs.
fn load_saved(ui: &MainWindow) {
    let (feed, log) = with_state(|st| {
        let Some(history) = &st.history else { return (Vec::new(), Vec::new()) };
        st.feed = history
            .recent_friend_feed(MAX_FEED)
            .unwrap_or_default()
            .iter()
            .map(|(time, change)| EventRow { time: day_time(*time).into(), text: describe_change(change).into() })
            .collect();
        st.friend_log = history.friend_log(MAX_FEED).unwrap_or_default().iter().map(log_row).collect();
        (st.feed.clone(), st.friend_log.clone())
    })
    .unwrap_or_default();
    ui.set_feed(ModelRc::new(VecModel::from(feed)));
    ui.set_friend_log(ModelRc::new(VecModel::from(log)));
}

/// "21:05" for today, "Nov 3 21:05" for earlier days.
fn day_time(t: NaiveDateTime) -> String {
    if t.date() == Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%b %-d %H:%M").to_string()
    }
}

fn log_row(e: &FriendLogEntry) -> EventRow {
    let text = match &e.kind {
        FriendLogKind::Added => format!("{} became your friend", e.display_name),
        FriendLogKind::Removed => format!("{} is no longer your friend", e.display_name),
        FriendLogKind::Renamed { from, to } => format!("{from} is now called {to}"),
        FriendLogKind::TrustChanged { from, to } => format!("{}: {from} → {to}", e.display_name),
    };
    // The log spans months, so always show the date.
    EventRow { time: e.time.format("%b %-d").to_string().into(), text: text.into() }
}

fn push_feed(ui: &MainWindow, time: NaiveDateTime, text: String) {
    crate::overlay_ui::feed(time.format("%H:%M").to_string(), text.clone());
    let rows = with_state(|st| {
        st.feed.insert(0, EventRow { time: day_time(time).into(), text: text.into() });
        st.feed.truncate(MAX_FEED);
        st.feed.clone()
    })
    .unwrap_or_default();
    ui.set_feed(ModelRc::new(VecModel::from(rows)));
}

fn describe_change(change: &FriendChange) -> String {
    match change {
        FriendChange::CameOnline { name, location, .. } => format!("{name} came online ({})", place_word(location)),
        FriendChange::WentOffline { name, .. } => format!("{name} went offline"),
        FriendChange::Moved { name, location, .. } => format!("{name} is now {}", place_word(location)),
        FriendChange::StatusChanged { name, status, description, .. } => {
            let label = Status::from_api(status).map(Status::label).unwrap_or(status.as_str());
            if description.is_empty() { format!("{name} is now {label}") } else { format!("{name} is now {label}: {description}") }
        }
        FriendChange::Added { name, .. } => format!("{name} is now your friend"),
        FriendChange::Removed { name, .. } => format!("{name} is no longer your friend"),
        FriendChange::AvatarChanged { name, .. } => format!("{name} changed avatar"),
        FriendChange::BioChanged { name, .. } => format!("{name} updated their bio"),
    }
}

fn with_article(word: &str) -> String {
    let article = if word.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
    format!("{article} {word}")
}

/// A location in words, without the world name (which may not be known yet).
fn place_word(location: &str) -> String {
    match location {
        "private" => "in a private world".into(),
        "traveling" => "traveling".into(),
        "offline" | "" => "on the website".into(),
        loc => match Location::parse(loc) {
            Some(l) => format!("in {} instance", with_article(&l.access.to_string())),
            None => "in game".into(),
        },
    }
}

/// A friend's place for the list and profile: the world name when known.
pub(crate) fn place_text(location: &str, world_name: Option<&str>) -> String {
    match (world_name, location) {
        (_, "private") => "In a private world".into(),
        (_, "traveling") => "Traveling".into(),
        (Some(world), loc) => match Location::parse(loc) {
            Some(l) => format!("{world} ({})", l.access),
            None => world.to_string(),
        },
        (None, loc) => match Location::parse(loc) {
            Some(l) => format!("In {} instance", with_article(&l.access.to_string())),
            None => "In game".into(),
        },
    }
}

pub(crate) fn show_friends(ui: &MainWindow) {
    let Some((summary, wanted)) = with_state(|st| {
        let list = &st.friends;
        let in_game = list.iter().filter(|v| matches!(v.friend.presence, Presence::InGame { .. })).count();
        let website = list.iter().filter(|v| v.friend.presence == Presence::Website).count();
        let summary = format!("{} friends · {in_game} in VRChat · {website} on another platform", list.len());

        let settings = st.settings.lock().unwrap().friends_list.clone();
        let favorites: Vec<FavoriteGroupInfo> = st
            .favorites
            .groups
            .iter()
            .filter(|g| g.kind == "friend")
            .map(|g| FavoriteGroupInfo {
                name: g.name.clone(),
                title: if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() },
                members: st.favorites.friends.iter().filter(|f| f.tags.contains(&g.name)).map(|f| f.favorite_id.clone()).collect(),
            })
            .collect();
        let friends: Vec<&Friend> = list.iter().map(|v| &v.friend).collect();
        let sections = friends_list::sections(&friends, &favorites, &settings);

        let mut rows = Vec::new();
        let mut icon_rows: HashMap<String, Vec<usize>> = HashMap::new();
        let mut wanted = Vec::new();
        // You, at the top (UI-PANEL-03).
        if let Some(me) = &st.me {
            let collapsed = settings.collapsed.iter().any(|k| k == "me");
            rows.push(FriendRow { header: true, key: "me".into(), collapsed, name: "ME".into(), ..Default::default() });
            if !collapsed {
                let url = me.icon_url().to_string();
                let icon = st.pictures.get(&picture_key(&url, ICON_PX)).cloned();
                if !url.is_empty() {
                    icon_rows.entry(url.clone()).or_default().push(rows.len());
                    if icon.is_none() {
                        wanted.push(PictureRequest { url, size: ICON_PX });
                    }
                }
                let place = match st.my_location.borrow().as_deref() {
                    Some(loc) => {
                        let known = Location::parse(loc).and_then(|l| st.world_briefs.get(&l.world_id).map(|w| w.name.clone()));
                        place_text(loc, st.my_world.clone().or(known).as_deref())
                    }
                    None => "Not in VRChat".to_string(),
                };
                rows.push(FriendRow {
                    index: -1,
                    name: me.display_name.clone().into(),
                    initial: lists::initial(&me.display_name),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    status: me.status.clone().into(),
                    place: place.into(),
                    note: me.status_description.clone().into(),
                    in_game: st.my_location.borrow().is_some(),
                    ..Default::default()
                });
            }
        }
        for sec in sections {
            let collapsed = settings.collapsed.contains(&sec.key);
            // Counts in parentheses after the name (UI-PANEL-03); favorite groups show used/total.
            let count = if sec.key.starts_with("fav:") {
                let used = favorites.iter().find(|g| format!("fav:{}", g.name) == sec.key).map(|g| g.members.len()).unwrap_or(0);
                format!("{used}/{FRIEND_GROUP_LIMIT}")
            } else {
                sec.members.len().to_string()
            };
            rows.push(FriendRow {
                header: true,
                key: sec.key.into(),
                collapsed,
                count: sec.members.len() as i32,
                name: format!("{} ({count})", sec.title.to_uppercase()).into(),
                ..Default::default()
            });
            if collapsed {
                continue;
            }
            for i in sec.members {
                let v = &list[i];
                let f = &v.friend;
                let (place, status, in_game) = match &f.presence {
                    Presence::InGame { location } => (place_text(location, v.world_name.as_deref()), f.user.status.clone(), true),
                    Presence::Website => (f.user.platform_name().to_string(), f.user.status.clone(), false),
                    Presence::Offline => ("Offline".to_string(), "offline".to_string(), false),
                };
                let url = f.user.icon_url().to_string();
                let icon = st.pictures.get(&picture_key(&url, ICON_PX)).cloned();
                if !url.is_empty() {
                    icon_rows.entry(url.clone()).or_default().push(rows.len());
                    if icon.is_none() {
                        wanted.push(PictureRequest { url, size: ICON_PX });
                    }
                }
                rows.push(FriendRow {
                    index: i as i32,
                    name: f.user.display_name.clone().into(),
                    initial: f.user.display_name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    status: status.into(),
                    place: place.into(),
                    note: f.user.status_description.clone().into(),
                    in_game,
                    ..Default::default()
                });
            }
        }
        // Once a run, say how many friends have a picture link, for checking the log.
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !list.is_empty() && !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let with_link = list.iter().filter(|v| !v.friend.user.icon_url().is_empty()).count();
            vrclc_core::applog::info(&format!("friends list: {} friends, {with_link} with a picture link, {} pictures to fetch", list.len(), wanted.len()));
        }
        st.friend_rows.set_vec(rows);
        st.icon_rows = icon_rows;
        (summary, wanted)
    }) else {
        return;
    };
    ui.set_friends_summary(summary.into());
    if let Some((online, total)) = with_state(|st| {
        (st.friends.iter().filter(|v| matches!(v.friend.presence, Presence::InGame { .. })).count(), st.friends.len())
    }) {
        ui.set_friends_tab_title(format!("Friends ({online}/{total})").into());
    }
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
}

/// A picture arrived: put it on every row and popup showing it.
fn show_picture(ui: &MainWindow, result: PictureResult) {
    let size = result.request.size;
    if size == crate::details_ui::VIEW_PX {
        // Full-size pictures only ever go to the viewer; they're too big to keep around.
        crate::details_ui::viewer_picture(ui, &result.request.url, result.picture.as_deref());
        return;
    }
    let Some(pic) = result.picture else { return };
    let image = if size == ICON_PX {
        round_icon(&pic.rgba, pic.width, pic.height)
    } else {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&pic.rgba, pic.width, pic.height))
    };
    let url = result.request.url;
    let key = picture_key(&url, size);
    let shown_in = with_state(|st| {
        st.pictures.insert(key.clone(), image.clone());
        st.lists.picture_arrived(&key, &image);
        if size == ICON_PX {
            for &i in st.icon_rows.get(&url).into_iter().flatten() {
                if let Some(mut row) = st.friend_rows.row_data(i) {
                    row.icon = image.clone();
                    row.has_icon = true;
                    st.friend_rows.set_row_data(i, row);
                }
            }
        }
        st.profile.is_some() || st.world.is_some() || st.avatar.is_some() || st.group.is_some()
    });
    if shown_in == Some(true) {
        crate::details_ui::refresh_soon(ui);
    }
}

/// The middle square of a picture, cut to a circle (so it's round with any renderer).
pub fn round_icon(rgba: &[u8], width: u32, height: u32) -> slint::Image {
    let side = width.min(height);
    let (x0, y0) = ((width - side) / 2, (height - side) / 2);
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let r = side as f32 / 2.0;
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % side, i as u32 / side);
        let src = (((y0 + y) * width + x0 + x) * 4) as usize;
        let [red, green, blue, alpha] = [rgba[src], rgba[src + 1], rgba[src + 2], rgba[src + 3]];
        // Distance from the centre; fade the last pixel for a smooth edge.
        let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
        let cover = (r - d + 0.5).clamp(0.0, 1.0);
        *p = slint::Rgba8Pixel { r: red, g: green, b: blue, a: (alpha as f32 * cover) as u8 };
    }
    slint::Image::from_rgba8(px)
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
