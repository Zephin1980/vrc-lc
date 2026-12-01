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
    Avatar, CurrentUser, FavoriteKind, GroupMember, LimitedUser, LimitedWorld, MessageKind, MyGroup, NewInstanceAccess, REGIONS, SavedMessage, Status,
    TwoFactorMethod, World, user_ids_in,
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

use crate::{EventRow, FriendRow, GroupView, MainWindow, MessageRow, NoticeRow, ProfileView, ResultRow, WorldView};

/// Pixel sizes pictures are fetched at: list icons, and the profile panel's picture.
const ICON_PX: u32 = 96;
const PICTURE_PX: u32 = 640;

/// How many feed and log rows to keep on screen.
const MAX_FEED: usize = 500;
/// How long a short message after an action stays in the status bar.
const TOAST_TIME: Duration = Duration::from_secs(6);

/// Who the profile panel is showing.
struct ProfileSubject {
    user: LimitedUser,
    presence: Option<Presence>,
    world_name: Option<String>,
    is_friend: bool,
}

struct UiState {
    tx: mpsc::Sender<Command>,
    settings: Arc<Mutex<Settings>>,
    /// The instance the game log says you're in, shared with the Instance tab.
    my_location: Rc<RefCell<Option<String>>>,
    history: Option<History>,
    two_factor_methods: Vec<TwoFactorMethod>,
    me: Option<Box<CurrentUser>>,
    friends: Vec<FriendView>,
    people: Vec<LimitedUser>,
    worlds: Vec<LimitedWorld>,
    /// The world the world panel shows (search result first, full details once loaded).
    world: Option<World>,
    favorites: FavoritesView,
    my_avatars: Vec<Avatar>,
    my_groups: Vec<MyGroup>,
    invite_messages: Vec<SavedMessage>,
    request_messages: Vec<SavedMessage>,
    group: Option<GroupDetail>,
    /// Whether the last page of members was full, so there may be more.
    more_members: bool,
    notices: Vec<Notification>,
    profile: Option<ProfileSubject>,
    /// Newest first.
    feed: Vec<EventRow>,
    /// Newest first.
    friend_log: Vec<EventRow>,
    toast_timer: Timer,
    /// Loaded pictures, by `picture_key`.
    pictures: HashMap<String, slint::Image>,
    /// The friends list as shown, updated in place when pictures arrive.
    friend_rows: Rc<VecModel<FriendRow>>,
    /// Which friend rows show which icon URL.
    icon_rows: HashMap<String, Vec<usize>>,
}

fn picture_key(url: &str, size: u32) -> String {
    format!("{size}:{url}")
}

thread_local! {
    // Lives on the UI thread; every callback and update runs there.
    static STATE: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut UiState) -> R) -> Option<R> {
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
                    let rules = notify_settings.lock().unwrap().notifications.clone();
                    for notice in notices_for(&update, &rules) {
                        // Sending talks to D-Bus and can block briefly; keep it off the runtime.
                        tokio::task::spawn_blocking(move || {
                            let _ = notify_rust::Notification::new().appname("VRC-LC").summary(&notice.title).body(&notice.body).show();
                        });
                    }
                    let _ = weak.upgrade_in_event_loop(move |ui| apply(&ui, update));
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
        profile: None,
        feed: Vec::new(),
        friend_log: Vec::new(),
        toast_timer: Timer::default(),
        pictures: HashMap::new(),
        friend_rows: Rc::new(VecModel::default()),
        icon_rows: HashMap::new(),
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
}

/// Tells the account task where you are, for Discord Rich Presence.
pub fn update_presence(input: Option<vrclc_core::discord::PresenceInput>) {
    let settings = with_state(|st| st.settings.lock().unwrap().discord.clone());
    if let Some(settings) = settings {
        send(Command::Presence { input, settings });
    }
}

fn send(cmd: Command) {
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
    ui.on_set_status(move |index, text| {
        let status = Status::ALL.get(index.max(0) as usize).copied().unwrap_or(Status::Active);
        send(Command::SetStatus { status, description: text.to_string() });
        if let Some(ui) = weak.upgrade() {
            toast(&ui, "Setting your status…");
        }
    });

    let weak = ui.as_weak();
    ui.on_save_preset(move |index, text| {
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
    ui.on_apply_preset(move |i| {
        let preset = with_state(|st| st.settings.lock().unwrap().status_presets.get(i.max(0) as usize).cloned()).flatten();
        if let (Some(p), Some(ui)) = (preset, weak.upgrade()) {
            let status = Status::from_api(&p.status).unwrap_or(Status::Active);
            ui.set_status_index(Status::ALL.iter().position(|s| *s == status).unwrap_or(1) as i32);
            ui.set_status_text(p.description.clone().into());
            send(Command::SetStatus { status, description: p.description });
            toast(&ui, "Setting your status…");
        }
    });
    let weak = ui.as_weak();
    ui.on_remove_preset(move |i| {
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
        with_state(|st| {
            if let Some(v) = st.friends.get(i.max(0) as usize) {
                st.profile = Some(ProfileSubject {
                    user: v.friend.user.clone(),
                    presence: Some(v.friend.presence.clone()),
                    world_name: v.world_name.clone(),
                    is_friend: true,
                });
                // The list has the basics; the full profile adds links, pronouns, dates.
                let _ = st.tx.try_send(Command::LoadUser { user_id: v.friend.user.id.clone() });
            }
        });
        ui.set_profile_source(0);
        show_profile(&ui);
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
    ui.on_profile_open_link(|i| {
        let link = with_state(|st| st.profile.as_ref().and_then(|p| p.user.bio_links.get(i.max(0) as usize).cloned())).flatten();
        if let Some(link) = link {
            open_in_browser(&link);
        }
    });
    let weak = ui.as_weak();
    ui.on_person_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let id = with_state(|st| {
            let user = st.people.get(i.max(0) as usize)?.clone();
            let friend = st.friends.iter().find(|v| v.friend.user.id == user.id);
            st.profile = Some(ProfileSubject {
                presence: friend.map(|v| v.friend.presence.clone()),
                world_name: friend.and_then(|v| v.world_name.clone()),
                is_friend: friend.is_some() || user.is_friend,
                user,
            });
            st.profile.as_ref().map(|p| p.user.id.clone())
        })
        .flatten();
        ui.set_profile_source(1);
        show_profile(&ui);
        // Search results are brief; fetch the full profile for the panel.
        if let Some(user_id) = id {
            send(Command::LoadUser { user_id });
        }
    });
    let weak = ui.as_weak();
    ui.on_profile_close(move || {
        with_state(|st| st.profile = None);
        if let Some(ui) = weak.upgrade() {
            show_profile(&ui);
        }
    });
    let weak = ui.as_weak();
    ui.on_profile_join(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(Some(location)) = with_state(|st| st.profile.as_ref().and_then(joinable_location)) {
            join_location(&ui, location);
        }
    });

    let weak = ui.as_weak();
    ui.on_world_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let id = with_state(|st| {
            let w = st.worlds.get(i.max(0) as usize)?.clone();
            st.world = Some(World {
                id: w.id.clone(),
                name: w.name,
                author_name: w.author_name,
                capacity: w.capacity,
                occupants: w.occupants,
                favorites: w.favorites,
                thumbnail_image_url: w.thumbnail_image_url,
                ..World::default()
            });
            st.profile = None;
            Some(w.id)
        })
        .flatten();
        show_profile(&ui);
        show_world(&ui);
        if let Some(world_id) = id {
            send(Command::LoadWorld { world_id });
        }
    });
    let weak = ui.as_weak();
    ui.on_close_world(move || {
        with_state(|st| st.world = None);
        if let Some(ui) = weak.upgrade() {
            show_world(&ui);
        }
    });
    let weak = ui.as_weak();
    ui.on_join_instance(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let location = with_state(|st| {
            let w = st.world.as_ref()?;
            let (instance, _) = w.instances.get(i.max(0) as usize)?;
            Some(format!("{}:{instance}", w.id))
        })
        .flatten();
        if let Some(location) = location {
            join_location(&ui, location);
        }
    });
    let weak = ui.as_weak();
    ui.on_create_instance(move |access, region| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(Some(world_id)) = with_state(|st| st.world.as_ref().map(|w| w.id.clone())) else { return };
        let access = NewInstanceAccess::ALL.get(access.max(0) as usize).copied().unwrap_or(NewInstanceAccess::FriendsPlus);
        let region = REGIONS.get(region.max(0) as usize).map(|(code, _)| *code).unwrap_or("us").to_string();
        send(Command::CreateInstance { world_id, access, region });
        toast(&ui, &format!("Starting a new {} instance…", access.label()));
    });
    let weak = ui.as_weak();
    ui.on_profile_invite(move |msg| {
        let Some(ui) = weak.upgrade() else { return };
        let target = with_state(|st| (st.profile.as_ref().map(|p| p.user.id.clone()), st.my_location.borrow().clone())).unwrap_or_default();
        match target {
            (Some(user_id), Some(location)) => send(Command::InviteFriend { user_id, location, message_slot: picked_slot(MessageKind::Invite, msg) }),
            (Some(_), None) => toast(&ui, "VRC-LC doesn't know which instance you're in yet. It reads that from VRChat's log once you join one."),
            _ => {}
        }
    });
    ui.on_profile_request_invite(|msg| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            send(Command::RequestInvite { user_id, message_slot: picked_slot(MessageKind::Request, msg) });
        }
    });
    ui.on_profile_add_friend(|| {
        if let Some(Some(user_id)) = with_state(|st| st.profile.as_ref().map(|p| p.user.id.clone())) {
            send(Command::SendFriendRequest { user_id });
        }
    });
    let weak = ui.as_weak();
    ui.on_profile_save_note(move |note| {
        let Some(ui) = weak.upgrade() else { return };
        let saved = with_state(|st| {
            let id = st.profile.as_ref()?.user.id.clone();
            st.history.as_mut()?.set_note(&id, &note, Local::now().naive_local()).ok()
        })
        .flatten();
        toast(&ui, if saved.is_some() { "Note saved." } else { "Couldn't save the note." });
    });


    ui.on_refresh_favorites(|| send(Command::LoadFavorites));
    ui.on_refresh_avatars(|| {
        send(Command::LoadMyAvatars);
        send(Command::LoadFavorites);
    });
    let weak = ui.as_weak();
    ui.on_open_fav_friend(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let found = with_state(|st| {
            let fav = st.favorites.friends.get(i.max(0) as usize)?;
            let v = st.friends.iter().find(|v| v.friend.user.id == fav.favorite_id)?.clone();
            st.profile = Some(ProfileSubject { user: v.friend.user.clone(), presence: Some(v.friend.presence.clone()), world_name: v.world_name.clone(), is_friend: true });
            Some(())
        })
        .flatten();
        if found.is_some() {
            ui.set_profile_source(0);
            ui.set_current_tab(1);
            show_profile(&ui);
        }
    });
    ui.on_remove_fav_friend(|i| {
        if let Some(Some(id)) = with_state(|st| st.favorites.friends.get(i.max(0) as usize).map(|f| f.id.clone())) {
            send(Command::RemoveFavorite { favorite_id: id });
        }
    });
    let weak = ui.as_weak();
    ui.on_open_fav_world(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let world = with_state(|st| {
            st.favorites.worlds.get(i.max(0) as usize).map(|w| World {
                id: w.id.clone(),
                name: w.name.clone(),
                author_name: w.author_name.clone(),
                capacity: w.capacity,
                occupants: w.occupants,
                ..World::default()
            })
        })
        .flatten();
        if let Some(world) = world {
            open_world(&ui, world);
        }
    });
    ui.on_remove_fav_world(|i| {
        if let Some(Some(id)) = with_state(|st| st.favorites.worlds.get(i.max(0) as usize).map(|w| w.favorite_id.clone())) {
            send(Command::RemoveFavorite { favorite_id: id });
        }
    });
    ui.on_use_my_avatar(|i| {
        if let Some(Some(id)) = with_state(|st| st.my_avatars.get(i.max(0) as usize).map(|a| a.id.clone())) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    ui.on_use_fav_avatar(|i| {
        if let Some(Some(id)) = with_state(|st| st.favorites.avatars.get(i.max(0) as usize).map(|a| a.id.clone())) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    ui.on_remove_fav_avatar(|i| {
        if let Some(Some(id)) = with_state(|st| st.favorites.avatars.get(i.max(0) as usize).map(|a| a.favorite_id.clone())) {
            send(Command::RemoveFavorite { favorite_id: id });
        }
    });
    let weak = ui.as_weak();
    ui.on_profile_toggle_favorite(move || {
        let Some(ui) = weak.upgrade() else { return };
        let action = with_state(|st| {
            let p = st.profile.as_ref()?;
            if !p.is_friend {
                return Some(Err(()));
            }
            Some(Ok(match st.favorites.friends.iter().find(|f| f.favorite_id == p.user.id) {
                Some(f) => Command::RemoveFavorite { favorite_id: f.id.clone() },
                None => Command::AddFavorite { kind: FavoriteKind::Friend, thing_id: p.user.id.clone() },
            }))
        })
        .flatten();
        match action {
            Some(Ok(cmd)) => send(cmd),
            Some(Err(())) => toast(&ui, "Only friends can be favorited."),
            None => {}
        }
    });
    ui.on_world_toggle_favorite(|| {
        let cmd = with_state(|st| {
            let w = st.world.as_ref()?;
            Some(match st.favorites.worlds.iter().find(|f| f.id == w.id) {
                Some(f) => Command::RemoveFavorite { favorite_id: f.favorite_id.clone() },
                None => Command::AddFavorite { kind: FavoriteKind::World, thing_id: w.id.clone() },
            })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });

    ui.on_refresh_groups(|| send(Command::LoadMyGroups));
    let weak = ui.as_weak();
    ui.on_group_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let id = with_state(|st| {
            let g = st.my_groups.get(i.max(0) as usize)?.clone();
            // Show the name right away; details follow.
            st.group = Some(GroupDetail {
                group: vrclc_core::api::Group { id: g.group_id.clone(), name: g.name, short_code: g.short_code, discriminator: g.discriminator, member_count: g.member_count, ..Default::default() },
                ..GroupDetail::default()
            });
            Some(g.group_id)
        })
        .flatten();
        show_group(&ui);
        if let Some(group_id) = id {
            send(Command::LoadGroup { group_id });
        }
    });
    let weak = ui.as_weak();
    ui.on_group_close(move || {
        with_state(|st| st.group = None);
        if let Some(ui) = weak.upgrade() {
            show_group(&ui);
        }
    });
    ui.on_group_represent(|on| {
        if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
            send(Command::RepresentGroup { group_id, on });
        }
    });
    ui.on_group_more_members(|| {
        if let Some(Some((group_id, offset))) = with_state(|st| st.group.as_ref().map(|g| (g.group.id.clone(), g.members.len()))) {
            send(Command::LoadMoreMembers { group_id, offset });
        }
    });
    let weak = ui.as_weak();
    ui.on_group_ban(move |text| {
        let Some(ui) = weak.upgrade() else { return };
        let ids = user_ids_in(&text);
        let Some(group_id) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())).flatten() else { return };
        match ids.as_slice() {
            [id] => send(Command::BanFromGroup { group_id, user_id: id.clone() }),
            _ => toast(&ui, "Enter one user ID, like usr_1234abcd-…"),
        }
    });
    ui.on_group_unban(|i| {
        let target = with_state(|st| {
            let g = st.group.as_ref()?;
            Some((g.group.id.clone(), g.bans.as_ref()?.get(i.max(0) as usize)?.user_id.clone()))
        })
        .flatten();
        if let Some((group_id, user_id)) = target {
            send(Command::UnbanFromGroup { group_id, user_id });
        }
    });
    ui.on_group_import_bans(|text| {
        let ids = user_ids_in(&text);
        if let Some(Some(group_id)) = with_state(|st| st.group.as_ref().map(|g| g.group.id.clone())) {
            if !ids.is_empty() {
                send(Command::ImportBans { group_id, user_ids: ids });
            }
        }
    });
    ui.on_count_user_ids(|text| user_ids_in(&text).len() as i32);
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
    ui.on_accept_notice(|i| {
        if let Some(Some(id)) = with_state(|st| st.notices.get(i.max(0) as usize).map(|n| n.id.clone())) {
            send(Command::AcceptFriendRequest { notification_id: id });
        }
    });
    ui.on_dismiss_notice(|i| {
        if let Some(Some(id)) = with_state(|st| st.notices.get(i.max(0) as usize).map(|n| n.id.clone())) {
            send(Command::HideNotification { notification_id: id });
        }
    });
}

/// Goes to an instance: a self-invite while VRChat runs, otherwise starts VRChat there.
fn join_location(ui: &MainWindow, location: String) {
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

fn region_name(code: &str) -> &str {
    REGIONS.iter().find(|(c, _)| *c == code).map(|(_, name)| *name).unwrap_or(code)
}

fn show_world(ui: &MainWindow) {
    let view = with_state(|st| {
        let signed_in = st.me.is_some();
        let Some(w) = &st.world else { return WorldView::default() };
        let instances: Vec<ResultRow> = w
            .instances
            .iter()
            .map(|(id, n)| {
                let loc = Location::parse(&format!("{}:{id}", w.id));
                let region = loc.as_ref().and_then(|l| l.region.clone()).map(|r| format!(" · {}", region_name(&r))).unwrap_or_default();
                let name = loc.map(|l| l.instance_name).unwrap_or_else(|| id.clone());
                let people = if w.capacity > 0 { format!("{n} of {} people", w.capacity) } else { format!("{n} people") };
                ResultRow { title: format!("#{name}{region}").into(), detail: people.into() }
            })
            .collect();
        let mut stats = format!("capacity {}", w.capacity);
        if w.visits > 0 {
            stats.push_str(&format!(" · {} visits", w.visits));
        }
        if w.favorites > 0 {
            stats.push_str(&format!(" · {} favorites", w.favorites));
        }
        WorldView {
            open: true,
            name: w.name.clone().into(),
            author: w.author_name.clone().into(),
            stats: stats.into(),
            description: w.description.clone().into(),
            instances: ModelRc::new(VecModel::from(instances)),
            signed_in,
            is_favorite: st.favorites.worlds.iter().any(|f| f.id == w.id),
        }
    })
    .unwrap_or_default();
    ui.set_world(view);
}

fn member_rows(list: &[GroupMember], what: &str) -> Vec<ResultRow> {
    list.iter()
        .map(|m| {
            let date = chrono::DateTime::parse_from_rfc3339(&m.since).map(|t| t.format("%b %-d, %Y").to_string()).unwrap_or_default();
            let detail = if date.is_empty() { m.user_id.clone() } else { format!("{what} {date} · {}", m.user_id) };
            ResultRow { title: m.display_name.clone().into(), detail: detail.into() }
        })
        .collect()
}

fn show_group(ui: &MainWindow) {
    let view = with_state(|st| {
        let Some(d) = &st.group else { return GroupView::default() };
        let g = &d.group;
        let representing = st.my_groups.iter().any(|m| m.group_id == g.id && m.is_representing);
        let posts: Vec<ResultRow> = d
            .posts
            .iter()
            .map(|p| {
                let date = chrono::DateTime::parse_from_rfc3339(&p.created_at).map(|t| t.format("%b %-d").to_string()).unwrap_or_default();
                let title = if p.title.is_empty() { "Post".to_string() } else { p.title.clone() };
                ResultRow { title: format!("{date} · {title}").into(), detail: p.text.replace('\n', " ").into() }
            })
            .collect();
        GroupView {
            open: true,
            name: g.name.clone().into(),
            code: format!("{}.{}", g.short_code, g.discriminator).into(),
            stats: format!("{} members, {} online", g.member_count, g.online_member_count).into(),
            description: g.description.clone().into(),
            representing,
            posts: ModelRc::new(VecModel::from(posts)),
            members: ModelRc::new(VecModel::from(member_rows(&d.members, "Joined"))),
            more_members: st.more_members,
            can_moderate: d.bans.is_some(),
            bans: ModelRc::new(VecModel::from(d.bans.as_deref().map(|b| member_rows(b, "Banned")).unwrap_or_default())),
        }
    })
    .unwrap_or_default();
    ui.set_group(view);
}

fn group_name(favs: &FavoritesView, tag: &str) -> String {
    favs.groups
        .iter()
        .find(|g| g.name == tag)
        .map(|g| if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() })
        .unwrap_or_else(|| tag.to_string())
}

fn show_favorites(ui: &MainWindow) {
    let (friends, worlds, avatars) = with_state(|st| {
        let favs = &st.favorites;
        let friends: Vec<ResultRow> = favs
            .friends
            .iter()
            .map(|f| {
                let view = st.friends.iter().find(|v| v.friend.user.id == f.favorite_id);
                let name = view.map(|v| v.friend.user.display_name.clone()).unwrap_or_else(|| "Not on your friends list".into());
                let place = view
                    .map(|v| match &v.friend.presence {
                        Presence::InGame { location } => place_text(location, v.world_name.as_deref()),
                        Presence::Website => "On the website".into(),
                        Presence::Offline => "Offline".into(),
                    })
                    .unwrap_or_default();
                let group = f.tags.first().map(|t| group_name(favs, t)).unwrap_or_default();
                ResultRow { title: name.into(), detail: format!("{group} · {place}").into() }
            })
            .collect();
        let worlds: Vec<ResultRow> = favs
            .worlds
            .iter()
            .map(|w| ResultRow {
                title: w.name.clone().into(),
                detail: format!("{} · by {} · {} people now", group_name(favs, &w.favorite_group), w.author_name, w.occupants).into(),
            })
            .collect();
        let avatars: Vec<ResultRow> = favs
            .avatars
            .iter()
            .map(|a| ResultRow { title: a.name.clone().into(), detail: format!("{} · by {}", group_name(favs, &a.favorite_group), a.author_name).into() })
            .collect();
        (friends, worlds, avatars)
    })
    .unwrap_or_default();
    ui.set_fav_friends(ModelRc::new(VecModel::from(friends)));
    ui.set_fav_worlds(ModelRc::new(VecModel::from(worlds)));
    ui.set_fav_avatars(ModelRc::new(VecModel::from(avatars)));
}

/// Opens the world panel on the Search tab and loads its details.
fn open_world(ui: &MainWindow, world: World) {
    let id = world.id.clone();
    with_state(|st| {
        st.world = Some(world);
        st.profile = None;
    });
    ui.set_current_tab(2);
    show_profile(ui);
    show_world(ui);
    send(Command::LoadWorld { world_id: id });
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
fn duration_words(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{m} min"),
        m if m < 24 * 60 && m % 60 != 0 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{} h", m / 60),
    }
}

/// The slot for the message picked in a profile's dropdown (0 means none).
fn picked_slot(kind: MessageKind, picked: i32) -> Option<u32> {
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
            ui.set_friends_summary("Sign in on the Account tab to see your friends.".into());
            ui.set_notices(ModelRc::default());
            with_state(|st| {
                st.me = None;
                st.notices.clear();
                st.profile = None;
            });
            show_profile(ui);
        }
        Update::NeedsTwoFactor { mut methods, message } => {
            // Offer the usual methods first; recovery codes last.
            methods.sort_by_key(|m| matches!(m, TwoFactorMethod::RecoveryCode));
            let labels: Vec<SharedString> = methods.iter().map(|m| method_label(*m).into()).collect();
            with_state(|st| st.two_factor_methods = methods);
            ui.set_two_factor_options(ModelRc::new(VecModel::from(labels)));
            ui.set_account_state(1);
            ui.set_account_message(message.unwrap_or_default().into());
        }
        Update::SignedIn { user, storage } => {
            ui.set_account_state(2);
            ui.set_account_message(SharedString::new());
            ui.set_signed_in_name(user.display_name.clone().into());
            ui.set_sign_in_storage(storage.into());
            show_me(ui, &user);
            with_state(|st| st.me = Some(user));
            send(Command::LoadNotifications);
            send(Command::LoadFavorites);
            send(Command::LoadMyAvatars);
            send(Command::LoadMyGroups);
            send(Command::LoadSavedMessages);
        }
        Update::Me(user) => {
            show_me(ui, &user);
            with_state(|st| st.me = Some(user));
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
            show_profile(ui);
        }
        Update::Picture(result) => show_picture(ui, result),
        Update::FriendChange { time, change } => push_feed(ui, time, describe_change(&change)),
        Update::Notification(n) => {
            let world = n.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (title, body) = match n.kind.as_str() {
                "invite" => (format!("{} invited you", n.sender_username), if world.is_empty() { String::new() } else { format!("to {world}") }),
                "requestInvite" => (format!("{} asked for an invite", n.sender_username), n.message.clone()),
                "friendRequest" => (format!("{} sent a friend request", n.sender_username), String::new()),
                _ => (describe_notification(&n), String::new()),
            };
            crate::overlay_ui::toast(title, body);
            push_feed(ui, Local::now().naive_local(), describe_notification(&n));
            send(Command::LoadNotifications);
        }
        Update::Notifications(list) => {
            let rows: Vec<NoticeRow> = list
                .iter()
                .map(|n| NoticeRow { time: notice_time(&n.created_at).into(), text: describe_notification(n).into(), can_accept: n.kind == "friendRequest" })
                .collect();
            ui.set_notices(ModelRc::new(VecModel::from(rows)));
            with_state(|st| st.notices = list);
        }
        Update::SearchResults { query, users, worlds } => {
            let people: Vec<ResultRow> = users
                .iter()
                .map(|u| {
                    let friend = with_state(|st| st.friends.iter().any(|v| v.friend.user.id == u.id)).unwrap_or(false);
                    let mut detail = u.trust_rank().to_string();
                    if friend || u.is_friend {
                        detail.push_str(" · Friend");
                    }
                    if !u.status_description.is_empty() {
                        detail.push_str(&format!(" · {}", u.status_description));
                    }
                    ResultRow { title: u.display_name.clone().into(), detail: detail.into() }
                })
                .collect();
            let my_name = with_state(|st| st.me.as_ref().map(|m| m.display_name.clone())).flatten().unwrap_or_default();
            let world_rows: Vec<ResultRow> = worlds
                .iter()
                .map(|w| {
                    let mine = !my_name.is_empty() && w.author_name == my_name;
                    let labs = if w.is_labs() { "Labs · " } else { "" };
                    let detail = match (mine, w.release_status.as_str()) {
                        (true, "private") => format!("Yours · Private · {labs}{} people now", w.occupants),
                        (true, _) => format!("Yours · Public · {labs}{} people now · capacity {}", w.occupants, w.capacity),
                        _ => format!("by {} · {labs}{} people now · capacity {}", w.author_name, w.occupants, w.capacity),
                    };
                    ResultRow { title: w.name.clone().into(), detail: detail.into() }
                })
                .collect();
            ui.set_people(ModelRc::new(VecModel::from(people)));
            ui.set_worlds(ModelRc::new(VecModel::from(world_rows)));
            toast(ui, &format!("{} people and {} worlds match \"{query}\"", users.len(), worlds.len()));
            with_state(|st| {
                st.people = users;
                st.worlds = worlds;
            });
        }
        Update::WorldInfo(world) => {
            with_state(|st| {
                if st.world.as_ref().is_some_and(|w| w.id == world.id) {
                    st.world = Some(*world);
                }
            });
            show_world(ui);
        }
        Update::InstanceCreated { location } => join_location(ui, location),
        Update::Favorites(favs) => {
            with_state(|st| st.favorites = *favs);
            show_favorites(ui);
            show_friends(ui);
            show_profile(ui);
            show_world(ui);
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
            let rows: Vec<ResultRow> = list
                .iter()
                .map(|g| {
                    let mut detail = format!("{}.{} · {} members", g.short_code, g.discriminator, g.member_count);
                    if g.is_representing {
                        detail.push_str(" · on your profile");
                    }
                    ResultRow { title: g.name.clone().into(), detail: detail.into() }
                })
                .collect();
            ui.set_my_groups(ModelRc::new(VecModel::from(rows)));
            with_state(|st| st.my_groups = list);
            show_group(ui);
        }
        Update::GroupDetail(detail) => {
            with_state(|st| {
                st.more_members = detail.members.len() >= 100;
                st.group = Some(*detail);
            });
            show_group(ui);
        }
        Update::GroupMembers { group_id, offset, members } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id && g.members.len() == offset) {
                    st.more_members = members.len() >= 100;
                    g.members.extend(members);
                }
            });
            show_group(ui);
        }
        Update::GroupBans { group_id, bans } => {
            with_state(|st| {
                if let Some(g) = st.group.as_mut().filter(|g| g.group.id == group_id) {
                    g.bans = bans;
                }
            });
            show_group(ui);
        }
        Update::MyAvatars(list) => {
            let rows: Vec<ResultRow> = list
                .iter()
                .map(|a| ResultRow { title: a.name.clone().into(), detail: (if a.release_status == "public" { "Public" } else { "Private" }).into() })
                .collect();
            ui.set_my_avatars(ModelRc::new(VecModel::from(rows)));
            with_state(|st| st.my_avatars = list);
        }
        Update::UserProfile(user) => {
            with_state(|st| {
                if let Some(p) = st.profile.as_mut().filter(|p| p.user.id == user.id) {
                    p.is_friend |= user.is_friend;
                    p.user = *user;
                }
            });
            show_profile(ui);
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
        ui.set_status_index(Status::ALL.iter().position(|s| *s == status).unwrap_or(1) as i32);
    }
    ui.set_status_text(me.status_description.clone().into());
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
    ui.set_presets(ModelRc::new(VecModel::from(labels)));
}

/// Where "Join" would take you for this person, if anywhere.
fn joinable_location(p: &ProfileSubject) -> Option<String> {
    let location = match &p.presence {
        Some(Presence::InGame { location }) => location.clone(),
        Some(_) => return None,
        None => p.user.location.clone(),
    };
    Location::parse(&location).map(|l| l.raw)
}

fn show_profile(ui: &MainWindow) {
    let mut wanted = None;
    let view = with_state(|st| {
        let Some(p) = &st.profile else { return ProfileView::default() };
        let u = &p.user;
        let in_game = matches!(p.presence, Some(Presence::InGame { .. }));
        let (status, status_label) = match &p.presence {
            Some(Presence::Offline) => ("offline".to_string(), "Offline"),
            _ => (u.status.clone(), Status::from_api(&u.status).map(Status::label).unwrap_or("Offline")),
        };
        let place = match &p.presence {
            Some(Presence::InGame { location }) => place_text(location, p.world_name.as_deref()),
            Some(Presence::Website) => "On the website".into(),
            Some(Presence::Offline) => "Offline".into(),
            None => String::new(),
        };
        let met = st
            .history
            .as_ref()
            .and_then(|h| h.times_met(&u.id).ok())
            .filter(|(n, _)| *n > 0)
            .map(|(n, last)| {
                let times = if n == 1 { "once".to_string() } else { format!("{n} times") };
                match last {
                    Some(t) => format!("In the same instance as you {times}, last on {}", t.format("%b %-d, %Y")),
                    None => format!("In the same instance as you {times}"),
                }
            })
            .unwrap_or_default();
        let my_note = st.history.as_ref().and_then(|h| h.note(&u.id).ok().flatten()).unwrap_or_default();
        let together = st.history.as_ref().and_then(|h| h.minutes_together(&u.id).ok()).unwrap_or(0);
        let met = match (met.is_empty(), together) {
            (_, 0) => met,
            (true, m) => format!("About {} together", duration_words(m)),
            (false, m) => format!("{met} · about {} together", duration_words(m)),
        };
        let grid = st.history.as_ref().and_then(|h| h.activity(&u.id).ok()).unwrap_or([[0; 24]; 7]);
        let max = grid.iter().flatten().copied().max().unwrap_or(0);
        let heat: Vec<i32> = grid.iter().flatten().map(|&m| if max == 0 { 0 } else { (m as u64 * 100 / max as u64) as i32 }).collect();
        let peak = (max > 0)
            .then(|| {
                let (d, h) = (0..7).flat_map(|d| (0..24).map(move |h| (d, h))).max_by_key(|&(d, h)| grid[d][h]).unwrap();
                let day = ["Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"][d];
                format!("Most often online on {day} around {h:02}:00")
            })
            .unwrap_or_default();
        let picture_url = u.picture_url();
        let mut picture = st.pictures.get(&picture_key(picture_url, PICTURE_PX)).cloned();
        if picture.is_none() && !picture_url.is_empty() {
            wanted = Some(PictureRequest { url: picture_url.to_string(), size: PICTURE_PX });
            // Until the big one arrives, show the list icon if it's here already.
            picture = st.pictures.get(&picture_key(u.icon_url(), ICON_PX)).cloned();
        }
        let mut facts = Vec::new();
        if let Ok(d) = chrono::NaiveDate::parse_from_str(&u.date_joined, "%Y-%m-%d") {
            facts.push(format!("Joined {}", d.format("%b %-d, %Y")));
        }
        if matches!(p.presence, Some(Presence::Offline) | None) {
            if let Ok(t) = chrono::DateTime::parse_from_rfc3339(&u.last_login) {
                facts.push(format!("Last online {}", t.with_timezone(&Local).format("%b %-d, %Y")));
            }
        }
        if let Some(platform) = platform_words(&u.last_platform) {
            facts.push(format!("Plays on {platform}"));
        }
        let languages: Vec<&str> = u.languages().into_iter().map(language_name).collect();
        let links: Vec<SharedString> = u.bio_links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
        ProfileView {
            open: true,
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            pronouns: u.pronouns.clone().into(),
            languages: languages.join(", ").into(),
            facts: facts.join(" · ").into(),
            links: ModelRc::new(VecModel::from(links)),
            name: u.display_name.clone().into(),
            status: status.into(),
            status_label: status_label.into(),
            status_note: u.status_description.clone().into(),
            trust: u.trust_rank().into(),
            place: place.into(),
            bio: u.bio.clone().into(),
            met: met.into(),
            my_note: my_note.into(),
            is_friend: p.is_friend,
            can_join: joinable_location(p).is_some(),
            can_invite: p.is_friend,
            can_request: p.is_friend && in_game,
            is_favorite: st.favorites.friends.iter().any(|f| f.favorite_id == u.id),
            heat: ModelRc::new(VecModel::from(heat)),
            peak: peak.into(),
        }
    })
    .unwrap_or_default();
    ui.set_profile(view);
    if let Some(req) = wanted {
        send(Command::LoadPictures { requests: vec![req], urgent: true });
    }
}

/// The platform someone last played on, in words.
fn platform_words(platform: &str) -> Option<&'static str> {
    match platform {
        "standalonewindows" => Some("PC"),
        "android" => Some("Android or Quest"),
        "ios" => Some("iPhone or iPad"),
        _ => None,
    }
}

/// VRChat's three-letter language tags in words.
fn language_name(code: &str) -> &str {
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
        other => format!("{} sent a notification ({other})", n.sender_username),
    }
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
fn place_text(location: &str, world_name: Option<&str>) -> String {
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

fn show_friends(ui: &MainWindow) {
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
        for sec in sections {
            let collapsed = settings.collapsed.contains(&sec.key);
            rows.push(FriendRow {
                header: true,
                key: sec.key.into(),
                collapsed,
                count: sec.members.len() as i32,
                name: sec.title.into(),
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
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
}

/// A picture arrived: put it on the friend rows and profile that show it.
fn show_picture(ui: &MainWindow, result: PictureResult) {
    let Some(pic) = result.picture else { return };
    let image = if result.request.size == ICON_PX {
        round_icon(&pic.rgba, pic.width, pic.height)
    } else {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&pic.rgba, pic.width, pic.height))
    };
    let url = result.request.url;
    let profile_shows_it = with_state(|st| {
        st.pictures.insert(picture_key(&url, result.request.size), image.clone());
        if result.request.size == ICON_PX {
            for &i in st.icon_rows.get(&url).into_iter().flatten() {
                if let Some(mut row) = st.friend_rows.row_data(i) {
                    row.icon = image.clone();
                    row.has_icon = true;
                    st.friend_rows.set_row_data(i, row);
                }
            }
        }
        st.profile.as_ref().is_some_and(|p| p.user.picture_url() == url)
    })
    .unwrap_or(false);
    if profile_shows_it {
        show_profile(ui);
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

/// Opens a web link from a profile in the default browser.
fn open_in_browser(link: &str) {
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
