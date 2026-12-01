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

use crate::lists::{self, ICON_PX, Item, Lists, PICTURE_PX, THUMB_PX, Target, picture_key};
use crate::{AvatarView, EventRow, FriendRow, GroupView, MainWindow, MessageRow, NoticeRow, ProfileView, ResultRow, RichRow, WorldView};

/// How many friends one favorite group holds (VRChat's limit; shown as "used/total").
const FRIEND_GROUP_LIMIT: usize = 150;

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
    /// The picture lists on the Search, Favorites, Avatars and Groups tabs.
    lists: Lists,
    /// The avatar the details popup shows.
    avatar: Option<Avatar>,
    /// Folded sections of the Favorites and Avatars lists, as "list/key".
    collapsed: std::collections::HashSet<String>,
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
        lists: Lists::default(),
        avatar: None,
        collapsed: Default::default(),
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
        let person = with_state(|st| {
            if i < 0 {
                st.me.as_ref().map(|m| (m.id.clone(), m.display_name.clone()))
            } else {
                st.friends.get(i as usize).map(|v| (v.friend.user.id.clone(), v.friend.user.display_name.clone()))
            }
        })
        .flatten();
        if let Some((id, name)) = person {
            open_person(&ui, &id, &name);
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
    ui.on_profile_open_link(|i| {
        let link = with_state(|st| st.profile.as_ref().and_then(|p| p.user.bio_links.get(i.max(0) as usize).cloned())).flatten();
        if let Some(link) = link {
            open_in_browser(&link);
        }
    });
    let weak = ui.as_weak();
    ui.on_detail_close(move || {
        with_state(|st| {
            st.profile = None;
            st.world = None;
            st.avatar = None;
        });
        if let Some(ui) = weak.upgrade() {
            ui.set_detail_kind(0);
        }
    });
    let weak = ui.as_weak();
    ui.on_list_clicked(move |list, row| {
        let Some(ui) = weak.upgrade() else { return };
        match with_state(|st| st.lists.target(&list, row.max(0) as usize)).flatten() {
            Some(Target::Person { id, name }) => open_person(&ui, &id, &name),
            Some(Target::World(id)) => open_world_by_id(&ui, &id),
            Some(Target::Avatar(id)) => open_avatar(&ui, &id),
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
    ui.on_profile_set_favorite(|i| {
        let cmd = with_state(|st| {
            let p = st.profile.as_ref()?;
            let group = picked_group(&st.favorites, FavoriteKind::Friend, i);
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::Friend, thing_id: p.user.id.clone(), group })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    ui.on_world_set_favorite(|i| {
        let cmd = with_state(|st| {
            let w = st.world.as_ref()?;
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::World, thing_id: w.id.clone(), group: picked_group(&st.favorites, FavoriteKind::World, i) })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    ui.on_avatar_set_favorite(|i| {
        let cmd = with_state(|st| {
            let a = st.avatar.as_ref()?;
            Some(Command::SetFavoriteGroup { kind: FavoriteKind::Avatar, thing_id: a.id.clone(), group: picked_group(&st.favorites, FavoriteKind::Avatar, i) })
        })
        .flatten();
        if let Some(cmd) = cmd {
            send(cmd);
        }
    });
    ui.on_avatar_use(|| {
        if let Some(Some(id)) = with_state(|st| st.avatar.as_ref().map(|a| a.id.clone())) {
            send(Command::SelectAvatar { avatar_id: id });
        }
    });
    let weak = ui.as_weak();
    ui.on_world_open_author(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(Some((id, name))) = with_state(|st| st.world.as_ref().map(|w| (w.author_id.clone(), w.author_name.clone()))) {
            if !id.is_empty() {
                open_person(&ui, &id, &name);
            }
        }
    });
    ui.on_group_open_link(|i| {
        let link = with_state(|st| st.group.as_ref().and_then(|g| g.group.links.get(i.max(0) as usize).cloned())).flatten();
        if let Some(link) = link {
            open_in_browser(&link);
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

/// Opens the details popup on a person, with what's known now; the full profile follows.
fn open_person(ui: &MainWindow, id: &str, name: &str) {
    with_state(|st| {
        let friend = st.friends.iter().find(|v| v.friend.user.id == id);
        let user = friend
            .map(|v| v.friend.user.clone())
            .or_else(|| st.people.iter().find(|u| u.id == id).cloned())
            .unwrap_or_else(|| LimitedUser { id: id.to_string(), display_name: name.to_string(), ..Default::default() });
        st.profile = Some(ProfileSubject {
            is_friend: friend.is_some() || user.is_friend,
            presence: friend.map(|v| v.friend.presence.clone()),
            world_name: friend.and_then(|v| v.world_name.clone()),
            user,
        });
        st.world = None;
        st.avatar = None;
    });
    ui.set_detail_kind(1);
    show_profile(ui);
    send(Command::LoadUser { user_id: id.to_string() });
}

/// Opens the details popup on a world, from whatever list it was in; details follow.
fn open_world_by_id(ui: &MainWindow, id: &str) {
    with_state(|st| {
        let world = if let Some(w) = st.worlds.iter().find(|w| w.id == id) {
            World {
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
            }
        } else if let Some(w) = st.favorites.worlds.iter().find(|w| w.id == id) {
            World {
                id: w.id.clone(),
                name: w.name.clone(),
                author_name: w.author_name.clone(),
                capacity: w.capacity,
                occupants: w.occupants,
                thumbnail_image_url: w.thumbnail_image_url.clone(),
                image_url: w.image_url.clone(),
                ..World::default()
            }
        } else {
            World { id: id.to_string(), name: "Loading…".into(), ..World::default() }
        };
        st.world = Some(world);
        st.profile = None;
        st.avatar = None;
    });
    ui.set_detail_kind(2);
    show_world(ui);
    send(Command::LoadWorld { world_id: id.to_string() });
}

fn open_avatar(ui: &MainWindow, id: &str) {
    let lookup = with_state(|st| {
        let (avatar, mine) = if let Some(a) = st.my_avatars.iter().find(|a| a.id == id) {
            (a.clone(), true)
        } else if let Some(a) = st.favorites.avatars.iter().find(|a| a.id == id) {
            let avatar = Avatar {
                id: a.id.clone(),
                name: a.name.clone(),
                author_name: a.author_name.clone(),
                thumbnail_image_url: a.thumbnail_image_url.clone(),
                image_url: a.image_url.clone(),
                release_status: a.release_status.clone(),
                ..Avatar::default()
            };
            (avatar, false)
        } else {
            (Avatar { id: id.to_string(), ..Avatar::default() }, false)
        };
        // Other people's private avatars can't be looked up; don't ask.
        let lookup = mine || avatar.release_status != "private";
        st.avatar = Some(avatar);
        st.profile = None;
        st.world = None;
        lookup
    })
    .unwrap_or(false);
    ui.set_detail_kind(3);
    show_avatar(ui);
    if lookup {
        send(Command::LoadAvatar { avatar_id: id.to_string() });
    }
}

/// The favorite groups of one kind, in VRChat's order.
fn fav_groups(favs: &FavoritesView, kind: FavoriteKind) -> Vec<&vrclc_core::api::FavoriteGroup> {
    favs.groups.iter().filter(|g| g.kind == kind.api_name()).collect()
}

fn fav_group_title(g: &vrclc_core::api::FavoriteGroup) -> String {
    if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() }
}

/// The favorite picker's choices ("Not a favorite", then each group with its count) and
/// which one is current, for something in group `current` (a group's tag), if any.
fn fav_choices(favs: &FavoritesView, kind: FavoriteKind, current: Option<&str>) -> (ModelRc<SharedString>, i32) {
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
fn picked_group(favs: &FavoritesView, kind: FavoriteKind, index: i32) -> Option<String> {
    if index <= 0 {
        return None;
    }
    fav_groups(favs, kind).get(index as usize - 1).map(|g| g.name.clone())
}

fn show_avatar(ui: &MainWindow) {
    let mut wanted = None;
    let view = with_state(|st| {
        let Some(a) = &st.avatar else { return AvatarView::default() };
        let url = if a.image_url.is_empty() { a.thumbnail_image_url.clone() } else { a.image_url.clone() };
        let mut picture = st.pictures.get(&picture_key(&url, PICTURE_PX)).cloned();
        if picture.is_none() && !url.is_empty() {
            wanted = Some(PictureRequest { url: url.clone(), size: PICTURE_PX });
            picture = st.pictures.get(&picture_key(&a.thumbnail_image_url, THUMB_PX)).cloned();
        }
        let mut facts = vec![if a.release_status == "public" { "Public".to_string() } else if a.release_status.is_empty() { String::new() } else { "Private".to_string() }];
        if a.version > 0 {
            facts.push(format!("version {}", a.version));
        }
        if let Some(d) = short_date(&a.updated_at) {
            facts.push(format!("updated {d}"));
        }
        if let Some(d) = short_date(&a.created_at) {
            facts.push(format!("uploaded {d}"));
        }
        facts.retain(|f| !f.is_empty());
        let platforms: Vec<String> = ["standalonewindows", "android", "ios"]
            .iter()
            .filter_map(|p| {
                let pkg = a.unity_packages.iter().find(|u| u.platform == *p && !u.performance_rating.is_empty()).or_else(|| a.unity_packages.iter().find(|u| u.platform == *p))?;
                let word = match *p {
                    "standalonewindows" => "PC",
                    "android" => "Android",
                    _ => "iOS",
                };
                Some(if pkg.performance_rating.is_empty() || pkg.performance_rating == "None" { word.to_string() } else { format!("{word} ({})", performance_words(&pkg.performance_rating)) })
            })
            .collect();
        let current = st.favorites.avatars.iter().find(|f| f.id == a.id).map(|f| f.favorite_group.as_str());
        let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::Avatar, current);
        AvatarView {
            name: (if a.name.is_empty() { "Avatar" } else { &a.name }).into(),
            author: a.author_name.clone().into(),
            description: a.description.clone().into(),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            facts: facts.join(" · ").into(),
            platforms: platforms.join(", ").into(),
            tags: vrclc_core::api::author_tags(&a.tags).join(" · ").into(),
            fav_groups,
            fav_index,
        }
    })
    .unwrap_or_default();
    ui.set_avatar(view);
    if let Some(req) = wanted {
        send(Command::LoadPictures { requests: vec![req], urgent: true });
    }
}

fn performance_words(rating: &str) -> &str {
    match rating {
        "VeryPoor" => "Very Poor",
        other => other,
    }
}

/// "Mar 4, 2021" from an ISO 8601 time; `None` for empty or "none".
fn short_date(iso: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
}

/// Sets a picture list and asks for the pictures it's missing.
fn set_list(name: &'static str, items: Vec<Item>) -> ModelRc<RichRow> {
    let (model, wanted) = with_state(|st| st.lists.set(name, items, &st.pictures)).unwrap_or_default();
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
    model
}

fn person_item(id: &str, name: &str, detail: String, status: &str, picture_url: &str) -> Item {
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

fn show_avatars(ui: &MainWindow) {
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

fn show_world(ui: &MainWindow) {
    let mut wanted = None;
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
        let mut stats = vec![if w.public_occupants + w.private_occupants > 0 {
            format!("{} people now ({} public, {} private)", w.occupants, w.public_occupants, w.private_occupants)
        } else {
            format!("{} people now", w.occupants)
        }];
        stats.push(if w.recommended_capacity > 0 && w.recommended_capacity != w.capacity {
            format!("capacity {} (best with {})", w.capacity, w.recommended_capacity)
        } else {
            format!("capacity {}", w.capacity)
        });
        if w.visits > 0 {
            stats.push(format!("{} visits", thousands(w.visits)));
        }
        if w.favorites > 0 {
            stats.push(format!("{} favorites", thousands(w.favorites)));
        }
        if w.popularity > 0 || w.heat > 0 {
            stats.push(format!("popularity {} · heat {}", w.popularity, w.heat));
        }
        let mut facts = Vec::new();
        if let Some(d) = short_date(&w.publication_date) {
            facts.push(format!("Published {d}"));
        } else if let Some(d) = short_date(&w.labs_publication_date) {
            facts.push(format!("In Labs since {d}"));
        }
        if let Some(d) = short_date(&w.updated_at) {
            facts.push(format!("Updated {d}"));
        }
        let platforms = vrclc_core::api::platform_list(&w.unity_packages);
        if !platforms.is_empty() {
            facts.push(platforms);
        }
        let badge = if w.release_status == "private" {
            "Private"
        } else if w.tags.iter().any(|t| t == "system_labs") {
            "Community Labs"
        } else {
            ""
        };
        let url = if w.image_url.is_empty() { w.thumbnail_image_url.clone() } else { w.image_url.clone() };
        let mut picture = st.pictures.get(&picture_key(&url, PICTURE_PX)).cloned();
        if picture.is_none() && !url.is_empty() {
            wanted = Some(PictureRequest { url: url.clone(), size: PICTURE_PX });
            picture = st.pictures.get(&picture_key(&w.thumbnail_image_url, THUMB_PX)).cloned();
        }
        let current = st.favorites.worlds.iter().find(|f| f.id == w.id).map(|f| f.favorite_group.as_str());
        let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::World, current);
        WorldView {
            open: true,
            name: w.name.clone().into(),
            author: w.author_name.clone().into(),
            stats: stats.join(" · ").into(),
            description: w.description.clone().into(),
            instances: ModelRc::new(VecModel::from(instances)),
            signed_in,
            is_favorite: current.is_some(),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            facts: facts.join(" · ").into(),
            badge: badge.into(),
            tags: vrclc_core::api::author_tags(&w.tags).join(" · ").into(),
            fav_groups,
            fav_index,
        }
    })
    .unwrap_or_default();
    ui.set_world(view);
    if let Some(req) = wanted {
        send(Command::LoadPictures { requests: vec![req], urgent: true });
    }
}

/// 48210 as "48,210".
fn thousands(n: u64) -> String {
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

fn member_items(list: &[GroupMember], what: &str) -> Vec<Item> {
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

fn show_group(ui: &MainWindow) {
    let mut wanted = Vec::new();
    let Some((view, members, bans)) = with_state(|st| {
        let Some(d) = &st.group else { return (GroupView::default(), Vec::new(), Vec::new()) };
        let g = &d.group;
        let mine = st.my_groups.iter().find(|m| m.group_id == g.id);
        let representing = mine.is_some_and(|m| m.is_representing);
        let posts: Vec<ResultRow> = d
            .posts
            .iter()
            .map(|p| {
                let date = chrono::DateTime::parse_from_rfc3339(&p.created_at).map(|t| t.format("%b %-d").to_string()).unwrap_or_default();
                let title = if p.title.is_empty() { "Post".to_string() } else { p.title.clone() };
                ResultRow { title: format!("{date} · {title}").into(), detail: p.text.replace('\n', " ").into() }
            })
            .collect();
        // The banner and icon, falling back to what the groups list had.
        let banner_url = if g.banner_url.is_empty() { mine.map(|m| m.banner_url.clone()).unwrap_or_default() } else { g.banner_url.clone() };
        let icon_url = if g.icon_url.is_empty() { mine.map(|m| m.icon_url.clone()).unwrap_or_default() } else { g.icon_url.clone() };
        let banner = st.pictures.get(&picture_key(&banner_url, PICTURE_PX)).cloned();
        let icon = st.pictures.get(&picture_key(&icon_url, ICON_PX)).cloned();
        if banner.is_none() && !banner_url.is_empty() {
            wanted.push(PictureRequest { url: banner_url, size: PICTURE_PX });
        }
        if icon.is_none() && !icon_url.is_empty() {
            wanted.push(PictureRequest { url: icon_url, size: ICON_PX });
        }
        let mut facts = Vec::new();
        facts.push(if g.privacy == "private" { "Private group".to_string() } else { "Public group".to_string() });
        facts.push(
            match g.join_state.as_str() {
                "open" => "anyone can join",
                "request" => "join by request",
                "invite" => "invite only",
                "closed" => "closed to new members",
                _ => "",
            }
            .to_string(),
        );
        if let Some(d) = short_date(&g.created_at) {
            facts.push(format!("created {d}"));
        }
        let languages: Vec<&str> = g.languages.iter().map(|l| language_name(l)).collect();
        if !languages.is_empty() {
            facts.push(format!("speaks {}", languages.join(", ")));
        }
        facts.retain(|f| !f.is_empty());
        let links: Vec<SharedString> = g.links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
        let view = GroupView {
            open: true,
            name: g.name.clone().into(),
            code: format!("{}.{}", g.short_code, g.discriminator).into(),
            stats: format!("{} members · {} online now", thousands(g.member_count as u64), thousands(g.online_member_count as u64)).into(),
            description: g.description.clone().into(),
            representing,
            posts: ModelRc::new(VecModel::from(posts)),
            members: ModelRc::default(),
            more_members: st.more_members,
            can_moderate: d.bans.is_some(),
            bans: ModelRc::default(),
            has_banner: banner.is_some(),
            banner: banner.unwrap_or_default(),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            facts: facts.join(" · ").into(),
            rules: g.rules.clone().into(),
            links: ModelRc::new(VecModel::from(links)),
        };
        let mut bans = member_items(d.bans.as_deref().unwrap_or_default(), "Banned");
        for b in &mut bans {
            b.row.action = "Unban".into();
        }
        (view, member_items(&d.members, "Joined"), bans)
    }) else {
        return;
    };
    let mut view = view;
    view.members = set_list("group-members", members);
    view.bans = set_list("group-bans", bans);
    ui.set_group(view);
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: true });
    }
}

fn group_name(favs: &FavoritesView, tag: &str) -> String {
    favs.groups
        .iter()
        .find(|g| g.name == tag)
        .map(|g| if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() })
        .unwrap_or_else(|| tag.to_string())
}

fn show_favorites(ui: &MainWindow) {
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
                st.world = None;
                st.avatar = None;
            });
            ui.set_detail_kind(0);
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
            show_friends(ui);
            send(Command::LoadNotifications);
            send(Command::LoadFavorites);
            send(Command::LoadMyAvatars);
            send(Command::LoadMyGroups);
            send(Command::LoadSavedMessages);
        }
        Update::Me(user) => {
            show_me(ui, &user);
            with_state(|st| st.me = Some(user));
            show_friends(ui);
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
        Update::Health(h) => crate::shell_ui::set_health(h),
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
            ui.set_unread(rows.len() as i32);
            ui.set_notices(ModelRc::new(VecModel::from(rows)));
            with_state(|st| st.notices = list);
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
            ui.set_people(set_list("search-people", people));
            ui.set_worlds(set_list("search-worlds", world_items));
        }
        Update::WorldInfo(world) => {
            with_state(|st| {
                if st.world.as_ref().is_some_and(|w| w.id == world.id) {
                    st.world = Some(*world);
                }
            });
            show_world(ui);
        }
        Update::AvatarInfo(avatar) => {
            with_state(|st| {
                if st.avatar.as_ref().is_some_and(|a| a.id == avatar.id) {
                    st.avatar = Some(*avatar);
                }
            });
            show_avatar(ui);
        }
        Update::InstanceCreated { location } => join_location(ui, location),
        Update::Favorites(favs) => {
            with_state(|st| st.favorites = *favs);
            show_favorites(ui);
            show_friends(ui);
            show_profile(ui);
            show_world(ui);
            show_avatar(ui);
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
            with_state(|st| st.my_avatars = list);
            show_avatars(ui);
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
        let current = st.favorites.friends.iter().find(|f| f.favorite_id == u.id).and_then(|f| f.tags.first()).map(String::as_str);
        let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::Friend, current);
        ProfileView {
            fav_groups,
            fav_index,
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
                    Some(loc) => place_text(loc, None),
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
    let Some(pic) = result.picture else { return };
    let size = result.request.size;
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
        let profile = st.profile.as_ref().is_some_and(|p| p.user.picture_url() == url || p.user.icon_url() == url);
        let world = st.world.as_ref().is_some_and(|w| w.image_url == url || w.thumbnail_image_url == url);
        let avatar = st.avatar.as_ref().is_some_and(|a| a.image_url == url || a.thumbnail_image_url == url);
        let group = st.group.is_some();
        (profile, world, avatar, group)
    });
    let Some((profile, world, avatar, group)) = shown_in else { return };
    if profile {
        show_profile(ui);
    }
    if world {
        show_world(ui);
    }
    if avatar {
        show_avatar(ui);
    }
    if group && size != THUMB_PX {
        show_group(ui);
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
