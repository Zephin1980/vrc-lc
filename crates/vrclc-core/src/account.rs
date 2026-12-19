//! The signed-in account: one async task that owns the API client, the saved sign-in,
//! the friends list and the pipeline connection. Frontends send [`Command`]s and receive
//! [`Update`]s; they never call the API directly.

use std::collections::{HashMap, HashSet};

use chrono::{Local, NaiveDateTime};
use tokio::sync::mpsc;

use crate::api::{
    ApiClient, ApiConfig, ApiError, Avatar, CurrentUser, Favorite, FavoriteGroup, FavoriteKind, FavoritedThing, Group, GroupMember, GroupPost,
    LabsFilter, LimitedUser, LimitedWorld, Login, MessageKind, MyGroup, NewInstanceAccess, SavedMessage, Status, TwoFactorMethod, World,
};
use crate::friend_history::{FriendLogEntry, FriendSnapshot};
use crate::history::History;
use crate::friends::{Friend, FriendChange, Friends, Presence};
use crate::location::Location;
use crate::pipeline::{self, Notification, PipelineConfig, PipelineEvent, PipelineStop};
use crate::secrets::SecretStore;

/// At most this many world lookups per friends refresh, to keep requests low.
const WORLD_LOOKUPS_PER_REFRESH: usize = 25;

#[derive(Debug, Clone)]
pub enum Command {
    SignIn { username: String, password: String },
    Verify { method: TwoFactorMethod, code: String },
    SignOut,
    RefreshFriends,
    SetStatus { status: Status, description: String },
    /// Join an instance: a self-invite while the game runs, otherwise the frontend launches.
    InviteMyself { location: String },
    InviteFriend { user_id: String, location: String, message_slot: Option<u32> },
    RequestInvite { user_id: String, message_slot: Option<u32> },
    LoadSavedMessages,
    SetSavedMessage { kind: MessageKind, slot: u32, text: String },
    SendFriendRequest { user_id: String },
    /// `include_labs` also looks through Community Labs worlds.
    Search { query: String, include_labs: bool },
    LoadNotifications,
    AcceptFriendRequest { notification_id: String },
    HideNotification { notification_id: String },
    /// Answers one of VRChat's newer notifications (`accept`, `decline`…).
    RespondNotification { notification_id: String, response_type: String, data: String },
    /// Deletes one of VRChat's newer notifications.
    DeleteNotification { notification_id: String },
    /// Fetch pictures; `urgent` ones go before any already waiting.
    LoadPictures { requests: Vec<crate::images::PictureRequest>, urgent: bool },
    /// Load a user's full profile (for a profile panel).
    LoadUser { user_id: String },
    LoadWorld { world_id: String },
    LoadAvatar { avatar_id: String },
    /// One tab of a person's details (UI-DET-PERSON-02).
    LoadUserTab { user_id: String, tab: UserTab },
    /// Name, picture and capacity of a world, for a person's current instance.
    LoadWorldBrief { world_id: String },
    /// A group's name, for group instances that only carry its `grp_…` ID.
    LoadGroupName { group_id: String },
    /// How many people are in an instance.
    LoadInstanceInfo { location: String },
    /// Removes a friend (asked for after a confirmation).
    Unfriend { user_id: String },
    /// Changes your own user record; `changes` uses VRChat's field names.
    UpdateProfile { changes: serde_json::Value },
    /// Changes your own profile page (bio, bioLinks, languages).
    UpdatePublicProfile { changes: serde_json::Value },
    /// Removes several friends, one at a time (after the two-step confirmation).
    BulkUnfriend { user_ids: Vec<String> },
    SearchGroups { query: String },
    LoadModerations,
    /// Undoes a block, mute… (`kind` as VRChat names it).
    Unmoderate { user_id: String, kind: String },
    /// Renames a favorite group and/or changes its visibility.
    UpdateFavoriteGroup { kind: FavoriteKind, name: String, display_name: Option<String>, visibility: Option<String> },
    /// Fetches profiles quietly (for tables): sends `UserBrief` for each.
    LoadUserBriefs { user_ids: Vec<String> },
    /// Counts mutual friends for each (sends `MutualCount`).
    LoadMutualCounts { user_ids: Vec<String> },
    /// Your VRChat note on someone (UI-DATA-05).
    SetUserNote { user_id: String, note: String },
    /// Puts a friend, world or avatar in the favorite group named `group` (moving it if
    /// it's in another), or takes it out of favorites with `None`.
    SetFavoriteGroup { kind: FavoriteKind, thing_id: String, group: Option<String> },
    LoadFavorites,
    /// Adds to your first favorite group of that kind.
    AddFavorite { kind: FavoriteKind, thing_id: String },
    /// Removes a favorite by its own ID (`fvrt_…`).
    RemoveFavorite { favorite_id: String },
    LoadMyAvatars,
    /// Adds each world or avatar to your first favorite group of that kind.
    ImportFavorites { kind: FavoriteKind, ids: Vec<String> },
    LoadMyGroups,
    LoadGroup { group_id: String },
    /// Something a group admin does (UI-DET-GROUP-ADMIN-01); the group reloads after.
    GroupAdmin { group_id: String, action: GroupAction },
    /// One member's roles, for the role picker.
    LoadMemberRoles { group_id: String, user_id: String },
    LoadMoreMembers { group_id: String, offset: usize },
    BanFromGroup { group_id: String, user_id: String },
    UnbanFromGroup { group_id: String, user_id: String },
    /// Bans every listed user who isn't banned already, one at a time.
    ImportBans { group_id: String, user_ids: Vec<String> },
    RepresentGroup { group_id: String, on: bool },
    /// Join (or ask to join), leave, or take back a join request.
    GroupMembership { group_id: String, action: Membership },
    SelectAvatar { avatar_id: String },
    CreateInstance { world_id: String, access: NewInstanceAccess, region: String },
    /// Where you are now, for Discord Rich Presence (`None`: not in a world).
    Presence { input: Option<crate::discord::PresenceInput>, settings: crate::discord::DiscordSettings },
}

/// A friend with the name of the world they're in, when known.
#[derive(Debug, Clone, PartialEq)]
pub struct FriendView {
    pub friend: Friend,
    pub world_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// Someone's profile page (bio, links, languages, public favorite lists).
    PublicProfile { user_id: String, profile: Box<crate::api::PublicProfile> },
    /// Working on something (signing in, loading friends).
    Busy(String),
    SignedOut { message: Option<String> },
    NeedsTwoFactor { methods: Vec<TwoFactorMethod>, message: Option<String> },
    SignedIn { user: Box<CurrentUser>, storage: &'static str },
    /// The whole friends list, sorted, after any change.
    Friends(Vec<FriendView>),
    FriendChange { time: NaiveDateTime, change: FriendChange },
    Notification(Notification),
    /// Friendships that changed since the last refresh (added, removed, renamed, trust).
    FriendLog(Vec<FriendLogEntry>),
    /// The signed-in user's profile changed (e.g. after setting the status).
    Me(Box<CurrentUser>),
    /// An action finished; a short message to show.
    Done(String),
    SearchResults { query: String, users: Vec<LimitedUser>, worlds: Vec<LimitedWorld> },
    /// Pending notifications, newest first.
    Notifications(Vec<Notification>),
    UserProfile(Box<LimitedUser>),
    WorldInfo(Box<World>),
    AvatarInfo(Box<Avatar>),
    /// The raw API data behind a details view (its ID: `usr_…`, `wrld_…`, `grp_…`, `avtr_…`).
    Json { id: String, json: serde_json::Value },
    /// The group someone shows on their profile (`None`: none).
    Represented { user_id: String, group: Option<crate::api::RepresentedGroup> },
    /// One tab of a person's details; `Err` with what VRChat said when it's not available.
    UserTab { user_id: String, tab: UserTab, items: Result<Vec<TabItem>, String> },
    /// A world's details, for places that show a world without opening it.
    WorldBrief(Box<World>),
    /// A group's name (`None`: VRChat wouldn't say).
    GroupName { group_id: String, name: Option<String> },
    GroupResults { query: String, groups: Vec<crate::api::Group> },
    Moderations(Vec<crate::api::PlayerModeration>),
    UserBrief(Box<LimitedUser>),
    MutualCount { user_id: String, count: usize },
    /// Bulk work in progress: done so far and the total.
    Progress { what: String, done: usize, total: usize },
    /// You switched to this avatar.
    AvatarWorn { avatar_id: String },
    InstanceInfo(Box<crate::api::InstanceInfo>),
    /// Download size per platform ("PC", "Android", "iOS") in bytes.
    WorldSizes { world_id: String, sizes: Vec<(String, u64)> },
    Favorites(Box<FavoritesView>),
    MyAvatars(Vec<Avatar>),
    MyGroups(Vec<MyGroup>),
    /// Your saved invite messages and invite-request messages, by slot.
    SavedMessages { invite: Vec<SavedMessage>, request: Vec<SavedMessage> },
    GroupDetail(Box<GroupDetail>),
    /// More members for an open group, starting at `offset`.
    GroupMembers { group_id: String, offset: usize, members: Vec<GroupMember> },
    /// The group's ban list changed (`None`: you can't see it).
    GroupBans { group_id: String, bans: Option<Vec<GroupMember>> },
    MemberRoles { group_id: String, user_id: String, role_ids: Vec<String> },
    /// A new instance was started; join it at `location`.
    InstanceCreated { location: String },
    /// Connection health for the status bar; sent when it changes.
    Health(Health),
    /// A picture asked for with `LoadPictures`.
    Picture(crate::images::PictureResult),
    /// Something went wrong but the account is still usable.
    Problem(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserTab {
    Groups,
    Worlds,
    FavoriteWorlds,
    Avatars,
    MutualFriends,
}

/// One tile in a details tab: a group, world, avatar or person.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TabItem {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub picture_url: String,
    /// Sub-section (own groups vs others; a favorite group's name).
    pub section: String,
    /// For people: their status word.
    pub status: String,
}

/// How VRC-LC's connections to VRChat are doing (UI-BAR-01).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    /// Whether VRChat's API answered the last request (`None`: nothing asked yet).
    pub servers: Option<bool>,
    pub servers_detail: String,
    /// The live connection (pipeline) is up.
    pub live: bool,
    /// When it last connected or dropped.
    pub live_since: Option<NaiveDateTime>,
    /// Why it last dropped.
    pub live_detail: String,
    /// Events received so far, for an events-per-minute rate.
    pub live_events: u64,
}

/// One group's page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupDetail {
    pub group: Group,
    pub posts: Vec<GroupPost>,
    pub members: Vec<GroupMember>,
    /// `None` when you don't have the right to see bans.
    pub bans: Option<Vec<GroupMember>>,
    pub json: serde_json::Value,
    pub announcement: Option<crate::api::GroupAnnouncement>,
    pub roles: Vec<crate::api::GroupRole>,
    /// Pictures from the group's first gallery.
    pub photos: Vec<String>,
    /// Your permissions in the group (`*` for the owner); empty if you aren't a member.
    pub permissions: Vec<String>,
    pub events: Vec<crate::api::GroupEvent>,
    /// `None` when you can't manage join requests.
    pub requests: Option<Vec<GroupMember>>,
}

/// What a group admin can do from VRC-LC (UI-DET-GROUP-ADMIN-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    Join,
    Leave,
    CancelRequest,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GroupAction {
    /// Name, description, rules, links, languages, joinState… with VRChat's field names.
    UpdateInfo(serde_json::Value),
    /// A new icon or banner from a picture file on this computer.
    SetPicture { banner: bool, path: std::path::PathBuf },
    Announce { title: String, text: String, notify: bool },
    RemoveAnnouncement,
    /// `visibility`: `group` or `public`.
    Post { title: String, text: String, visibility: String, notify: bool },
    DeletePost { post_id: String },
    /// The create-event body (title, description, startsAt, endsAt, category…).
    CreateEvent(serde_json::Value),
    DeleteEvent { event_id: String },
    /// Creates (`role_id` empty) or changes a role.
    SaveRole { role_id: String, role: serde_json::Value },
    DeleteRole { role_id: String },
    SetMemberRole { user_id: String, role_id: String, on: bool },
    Kick { user_id: String },
    AnswerJoinRequest { user_id: String, accept: bool, block: bool },
}

/// All favorites, for the Favorites and Avatars tabs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FavoritesView {
    pub groups: Vec<FavoriteGroup>,
    pub friends: Vec<Favorite>,
    pub worlds: Vec<FavoritedThing>,
    pub avatars: Vec<FavoritedThing>,
    /// How many favorites each group holds, by kind.
    pub limits: crate::api::FavoriteLimitsPerGroup,
}

pub struct AccountConfig {
    pub api: ApiConfig,
    pub pipeline: PipelineConfig,
    /// Where to keep the friend log and activity feed. `None` keeps nothing.
    pub history_path: Option<std::path::PathBuf>,
    /// Where to keep downloaded pictures. `None` downloads them every time.
    pub picture_cache: Option<std::path::PathBuf>,
}

impl Default for AccountConfig {
    fn default() -> Self {
        Self { api: ApiConfig::default(), pipeline: PipelineConfig::default(), history_path: History::default_path(), picture_cache: crate::images::default_cache_dir() }
    }
}

struct State {
    api: ApiClient,
    store: SecretStore,
    pipeline_config: PipelineConfig,
    friends: Friends,
    world_names: HashMap<String, String>,
    pending_two_factor: Vec<TwoFactorMethod>,
    pipeline: Option<(tokio::task::JoinHandle<PipelineStop>, mpsc::Receiver<PipelineEvent>)>,
    /// Whether the current pipeline has connected before (so the next connect is a reconnect).
    pipeline_was_connected: bool,
    /// The last friends list load failed (say a 502 right after a reconnect); retry soon
    /// rather than at the next 10-minute re-sync.
    friends_failed: bool,
    history: Option<History>,
    me: Option<Box<CurrentUser>>,
    /// Your own worlds, loaded on the first search.
    my_worlds: Option<Vec<LimitedWorld>>,
    discord: Option<crate::discord::DiscordPresence>,
    world_details: HashMap<String, crate::discord::WorldDetails>,
    pictures: mpsc::UnboundedSender<(crate::images::PictureRequest, bool)>,
    /// Pictures asked for already, so each is fetched once.
    pictures_requested: HashSet<crate::images::PictureRequest>,
    health: Health,
    /// The health last sent to the frontend.
    health_sent: Health,
    /// Download sizes already looked up, by (file, version).
    file_sizes: HashMap<(String, u32), u64>,
    /// Commands from the app. Long jobs look here between steps so clicks aren't held up.
    inbox: mpsc::Receiver<Command>,
    /// Long jobs that arrived while another was running; they run next, in order.
    deferred: std::collections::VecDeque<Command>,
}

/// Jobs that make many requests; others go ahead of them.
fn is_long_job(cmd: &Command) -> bool {
    matches!(cmd, Command::LoadUserBriefs { .. } | Command::LoadMutualCounts { .. } | Command::BulkUnfriend { .. })
}

/// Called between the steps of a long job: handles anything you've clicked since, so a
/// profile you open isn't stuck behind 300 mutual-friend lookups. Other long jobs wait.
async fn let_clicks_through(st: &mut State, send: &impl Fn(Update)) {
    while let Ok(cmd) = st.inbox.try_recv() {
        if is_long_job(&cmd) {
            st.deferred.push_back(cmd);
        } else {
            Box::pin(handle_command(st, cmd, send)).await;
        }
    }
}

/// Runs until `commands` is closed. `send` delivers updates to the frontend.
pub async fn run(config: AccountConfig, store: SecretStore, commands: mpsc::Receiver<Command>, send: impl Fn(Update)) {
    let api = match ApiClient::new(config.api) {
        Ok(api) => api,
        Err(e) => return send(Update::Problem(e.to_string())),
    };
    let history = config.history_path.as_deref().and_then(|p| History::open(p).ok());
    let (pictures, picture_requests) = mpsc::unbounded_channel();
    let (picture_done, mut pictures_done) = mpsc::unbounded_channel();
    tokio::spawn(crate::images::run_fetcher(api.picture_fetcher(config.picture_cache), picture_requests, picture_done));
    let mut st = State {
        api,
        store,
        pipeline_config: config.pipeline,
        friends: Friends::default(),
        world_names: HashMap::new(),
        pending_two_factor: Vec::new(),
        pipeline: None,
        pipeline_was_connected: false,
        friends_failed: false,
        history,
        me: None,
        my_worlds: None,
        discord: None,
        world_details: HashMap::new(),
        pictures,
        pictures_requested: HashSet::new(),
        health: Health::default(),
        health_sent: Health::default(),
        file_sizes: HashMap::new(),
        inbox: commands,
        deferred: std::collections::VecDeque::new(),
    };

    restore(&mut st, &send).await;

    // A safety net under the live connection: reload the friends list now and then, in
    // case events were missed.
    let mut resync = tokio::time::interval_at(tokio::time::Instant::now() + RESYNC_EVERY, RESYNC_EVERY);
    resync.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut retry_armed = false;
    loop {
        if let Some(cmd) = st.deferred.pop_front() {
            handle_command(&mut st, cmd, &send).await;
            continue;
        }
        // Wait for a command, or a pipeline event while connected.
        let event = async {
            match &mut st.pipeline {
                Some((_, rx)) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            cmd = st.inbox.recv() => match cmd {
                Some(cmd) => handle_command(&mut st, cmd, &send).await,
                None => break,
            },
            Some(done) = pictures_done.recv() => send(Update::Picture(done)),
            _ = resync.tick() => {
                retry_armed = false;
                if st.me.is_some() && st.pipeline.is_some() {
                    load_friends(&mut st, &send, true).await;
                    reload_my_groups(&mut st, &send).await;
                } else {
                    st.friends_failed = false;
                }
            }
            ev = event => match ev {
                Some(ev) => handle_pipeline(&mut st, ev, &send).await,
                None => pipeline_stopped(&mut st, &send).await,
            },
        }
        if st.friends_failed && !retry_armed {
            retry_armed = true;
            crate::applog::info("friends list: trying again in 30 seconds");
            resync.reset_at(tokio::time::Instant::now() + FRIENDS_RETRY);
        }
        report_health(&mut st, &send);
    }
    stop_pipeline(&mut st);
}

async fn restore(st: &mut State, send: &impl Fn(Update)) {
    let tokens = match st.store.load().await {
        Ok(Some(t)) => t,
        Ok(None) => return send(Update::SignedOut { message: None }),
        Err(e) => return send(Update::SignedOut { message: Some(format!("Couldn't read the saved sign-in ({e}). Please sign in.")) }),
    };
    send(Update::Busy("Signing in…".into()));
    st.api.restore_session(&tokens);
    match st.api.current_user().await {
        Ok(Login::SignedIn(user)) => signed_in(st, user, send).await,
        Ok(Login::NeedsTwoFactor(methods)) => {
            st.pending_two_factor = methods.clone();
            send(Update::NeedsTwoFactor { methods, message: None });
        }
        Err(ApiError::Unauthorized(_)) => {
            let _ = st.store.clear().await;
            send(Update::SignedOut { message: Some("Your saved sign-in has expired. Please sign in again.".into()) });
        }
        Err(e) => send(Update::SignedOut { message: Some(format!("Couldn't sign in: {e}")) }),
    }
}

async fn handle_command(st: &mut State, cmd: Command, send: &impl Fn(Update)) {
    match cmd {
        Command::SignIn { username, password } => {
            send(Update::Busy("Signing in…".into()));
            match st.api.login(&username, &password).await {
                Ok(Login::SignedIn(user)) => signed_in(st, user, send).await,
                Ok(Login::NeedsTwoFactor(methods)) => {
                    st.pending_two_factor = methods.clone();
                    send(Update::NeedsTwoFactor { methods, message: None });
                }
                Err(ApiError::Unauthorized(m)) => send(Update::SignedOut { message: Some(m) }),
                Err(e) => send(Update::SignedOut { message: Some(e.to_string()) }),
            }
        }
        Command::Verify { method, code } => {
            send(Update::Busy("Checking the code…".into()));
            let methods = st.pending_two_factor.clone();
            match st.api.verify_two_factor(method, &code).await {
                Ok(true) => match st.api.current_user().await {
                    Ok(Login::SignedIn(user)) => signed_in(st, user, send).await,
                    Ok(Login::NeedsTwoFactor(methods)) => send(Update::NeedsTwoFactor { methods, message: Some("VRChat still wants a code.".into()) }),
                    Err(e) => send(Update::SignedOut { message: Some(e.to_string()) }),
                },
                Ok(false) => send(Update::NeedsTwoFactor { methods, message: Some("That code didn't work. Check it and try again.".into()) }),
                Err(e) => send(Update::NeedsTwoFactor { methods, message: Some(e.to_string()) }),
            }
        }
        Command::SignOut => {
            stop_pipeline(st);
            let _ = st.api.logout().await;
            if let Err(e) = st.store.clear().await {
                send(Update::Problem(format!("Signed out, but the saved sign-in couldn't be removed: {e}")));
            }
            st.friends = Friends::default();
            st.me = None;
            st.my_worlds = None;
            send(Update::Friends(Vec::new()));
            send(Update::SignedOut { message: None });
        }
        Command::RefreshFriends => refresh_friends(st, send).await,
        Command::SetStatus { status, description } => {
            let Some(id) = st.me.as_ref().map(|m| m.id.clone()) else {
                crate::applog::warn("set status: not signed in yet, nothing sent");
                return send(Update::Problem("Not signed in yet.".into()));
            };
            match st.api.set_status(&id, status, &description).await {
                Ok(me) => {
                    crate::applog::info(&format!(
                        "set status: asked for {:?} {:?}; VRChat now reports {:?} {:?}",
                        status.api_name(),
                        description,
                        me.status,
                        me.status_description
                    ));
                    let me = Box::new(me);
                    st.me = Some(me.clone());
                    send(Update::Me(me));
                    send(Update::Done(format!("Status set to {}", status.label())));
                }
                Err(e) => report(st, e, "Couldn't set your status", send).await,
            }
        }
        Command::InviteMyself { location } => match st.api.invite_myself(&location).await {
            Ok(()) => send(Update::Done("Invite sent to you in VRChat. Accept it in game to go there.".into())),
            Err(e) => report(st, e, "Couldn't send the invite", send).await,
        },
        Command::InviteFriend { user_id, location, message_slot } => match st.api.invite_user(&user_id, &location, message_slot).await {
            Ok(()) => send(Update::Done("Invite sent.".into())),
            Err(e) => report(st, e, "Couldn't send the invite", send).await,
        },
        Command::RequestInvite { user_id, message_slot } => match st.api.request_invite(&user_id, message_slot).await {
            Ok(()) => send(Update::Done("Invite requested.".into())),
            Err(e) => report(st, e, "Couldn't request an invite", send).await,
        },
        Command::SendFriendRequest { user_id } => match st.api.send_friend_request(&user_id).await {
            Ok(()) => send(Update::Done("Friend request sent.".into())),
            Err(e) => report(st, e, "Couldn't send the friend request", send).await,
        },
        Command::Search { query, include_labs } => {
            let query = query.trim().to_string();
            if query.is_empty() {
                return;
            }
            send(Update::Busy(format!("Searching for \"{query}\"…")));
            let users = st.api.search_users(&query, 30).await;
            let worlds = st.api.search_worlds(&query, 30, LabsFilter::Exclude).await;
            let labs = match include_labs {
                true => st.api.search_worlds(&query, 30, LabsFilter::Only).await,
                false => Ok(Vec::new()),
            };
            let worlds = worlds.and_then(|mut w| {
                w.extend(labs?);
                Ok(w)
            });
            // Search only finds public worlds, so look through your own too (loaded once).
            if st.my_worlds.is_none() {
                match st.api.my_worlds().await {
                    Ok(mine) => {
                        crate::applog::info(&format!("search: found {} worlds of yours", mine.len()));
                        st.my_worlds = Some(mine);
                    }
                    Err(e) => crate::applog::warn(&format!("search: couldn't list your worlds: {e}")),
                }
            }
            match (users, worlds) {
                (Ok(users), Ok(public)) => {
                    let q = query.to_lowercase();
                    let mut worlds: Vec<LimitedWorld> =
                        st.my_worlds.iter().flatten().filter(|w| w.name.to_lowercase().contains(&q) || w.id == query).cloned().collect();
                    for w in public {
                        if !worlds.iter().any(|m| m.id == w.id) {
                            worlds.push(w);
                        }
                    }
                    send(Update::SearchResults { query, users, worlds })
                }
                (Err(e), _) | (_, Err(e)) => report(st, e, "Search failed", send).await,
            }
        }
        Command::LoadNotifications => match st.api.all_notifications().await {
            Ok(mut list) => {
                list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                send(Update::Notifications(list));
            }
            Err(e) => report(st, e, "Couldn't load notifications", send).await,
        },
        Command::AcceptFriendRequest { notification_id } => match st.api.accept_friend_request(&notification_id).await {
            Ok(()) => {
                send(Update::Done("Friend request accepted.".into()));
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't accept the friend request", send).await,
        },
        Command::RespondNotification { notification_id, response_type, data } => {
            match st.api.respond_notification_v2(&notification_id, &response_type, &data).await {
                Ok(()) => {
                    send(Update::Done("Done.".into()));
                    if let Ok(list) = st.api.all_notifications().await {
                        send(Update::Notifications(list));
                    }
                }
                Err(e) => report(st, e, "Couldn't answer that notification", send).await,
            }
        }
        Command::DeleteNotification { notification_id } => match st.api.delete_notification_v2(&notification_id).await {
            Ok(()) => {
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't delete that notification", send).await,
        },
        Command::HideNotification { notification_id } => match st.api.hide_notification(&notification_id).await {
            Ok(()) => {
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't dismiss the notification", send).await,
        },
        Command::Presence { input, settings } => {
            if !settings.enabled || settings.application_id.trim().is_empty() {
                if let Some(d) = &st.discord {
                    d.show(settings.application_id.trim(), None);
                }
                return;
            }
            // World size and picture come from the API, once per world.
            if let Some(world_id) = input.as_ref().map(|i| i.location.world_id.clone()) {
                if st.me.is_some() && !st.world_details.contains_key(&world_id) {
                    if let Ok(w) = st.api.world(&world_id).await {
                        st.world_names.insert(world_id.clone(), w.name.clone());
                        st.world_details.insert(world_id, crate::discord::WorldDetails { capacity: w.capacity, thumbnail_url: w.thumbnail_image_url });
                    }
                }
            }
            let world = input.as_ref().and_then(|i| st.world_details.get(&i.location.world_id));
            let spec = crate::discord::presence_for(input.as_ref(), world, &settings);
            st.discord.get_or_insert_with(crate::discord::DiscordPresence::start).show(settings.application_id.trim(), spec);
        }
        Command::LoadFavorites => load_favorites(st, send).await,
        Command::LoadSavedMessages => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            let invite = st.api.saved_messages(&me, MessageKind::Invite).await;
            let request = st.api.saved_messages(&me, MessageKind::Request).await;
            match (invite, request) {
                (Ok(invite), Ok(request)) => send(Update::SavedMessages { invite, request }),
                (Err(e), _) | (_, Err(e)) => report(st, e, "Couldn't load your saved messages", send).await,
            }
        }
        Command::SetSavedMessage { kind, slot, text } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.set_saved_message(&me, kind, slot, text.trim()).await {
                Ok(_) => {
                    send(Update::Done("Message saved.".into()));
                    let invite = st.api.saved_messages(&me, MessageKind::Invite).await.unwrap_or_default();
                    let request = st.api.saved_messages(&me, MessageKind::Request).await.unwrap_or_default();
                    send(Update::SavedMessages { invite, request });
                }
                Err(e) => report(st, e, "Couldn't save the message", send).await,
            }
        }
        Command::LoadMyGroups => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.my_groups(&me).await {
                Ok(list) => send(Update::MyGroups(list)),
                Err(e) => report(st, e, "Couldn't load your groups", send).await,
            }
        }
        Command::LoadGroup { group_id } => load_group(st, &group_id, send).await,
        Command::GroupAdmin { group_id, action } => {
            let done = match group_admin(&st.api, &group_id, action).await {
                Ok(done) => done,
                Err(e) => return report(st, e, "VRChat didn't make that change", send).await,
            };
            crate::applog::info(&format!("group {group_id}: {done}"));
            send(Update::Done(done));
            load_group(st, &group_id, send).await;
        }
        Command::LoadMemberRoles { group_id, user_id } => match st.api.group_member_roles(&group_id, &user_id).await {
            Ok(role_ids) => send(Update::MemberRoles { group_id, user_id, role_ids }),
            Err(e) => report(st, e, "Couldn't load that member's roles", send).await,
        },
        Command::LoadMoreMembers { group_id, offset } => match st.api.group_members(&group_id, offset).await {
            Ok(members) => send(Update::GroupMembers { group_id, offset, members }),
            Err(e) => report(st, e, "Couldn't load more members", send).await,
        },
        Command::BanFromGroup { group_id, user_id } => match st.api.ban_from_group(&group_id, &user_id).await {
            Ok(()) => {
                send(Update::Done("Banned.".into()));
                let bans = all_bans(&st.api, &group_id).await;
                send(Update::GroupBans { group_id, bans });
            }
            Err(e) => report(st, e, "Couldn't ban that user", send).await,
        },
        Command::UnbanFromGroup { group_id, user_id } => match st.api.unban_from_group(&group_id, &user_id).await {
            Ok(()) => {
                send(Update::Done("Unbanned.".into()));
                let bans = all_bans(&st.api, &group_id).await;
                send(Update::GroupBans { group_id, bans });
            }
            Err(e) => report(st, e, "Couldn't unban that user", send).await,
        },
        Command::ImportBans { group_id, user_ids } => {
            let already: HashSet<String> = all_bans(&st.api, &group_id).await.unwrap_or_default().into_iter().map(|b| b.user_id).collect();
            let todo: Vec<&String> = user_ids.iter().filter(|id| !already.contains(*id)).collect();
            let (mut done, mut failed) = (0, 0);
            for (i, id) in todo.iter().enumerate() {
                send(Update::Busy(format!("Banning {} of {}…", i + 1, todo.len())));
                match st.api.ban_from_group(&group_id, id).await {
                    Ok(()) => done += 1,
                    Err(ApiError::Unauthorized(_)) => return session_expired(st, send).await,
                    Err(_) => failed += 1,
                }
            }
            let skipped = user_ids.len() - todo.len();
            send(Update::Done(format!("Import finished: {done} banned, {skipped} already banned, {failed} failed.")));
            let bans = all_bans(&st.api, &group_id).await;
            send(Update::GroupBans { group_id, bans });
        }
        Command::GroupMembership { group_id, action } => {
            let result = match action {
                Membership::Join => st.api.join_group(&group_id).await.map(|status| match status.as_str() {
                    "requested" => "Asked to join. The group's moderators will decide.",
                    _ => "Joined the group.",
                }),
                Membership::Leave => st.api.leave_group(&group_id).await.map(|()| "Left the group."),
                Membership::CancelRequest => st.api.cancel_group_request(&group_id).await.map(|()| "Join request taken back."),
            };
            match result {
                Ok(done) => {
                    crate::applog::info(&format!("group {group_id}: {done}"));
                    send(Update::Done(done.into()));
                    reload_my_groups(st, send).await;
                    load_group(st, &group_id, send).await;
                }
                Err(e) => report(st, e, "VRChat didn't change your membership", send).await,
            }
        }
        Command::RepresentGroup { group_id, on } => match st.api.represent_group(&group_id, on).await {
            Ok(()) => {
                send(Update::Done(if on { "This group now shows on your profile." } else { "This group no longer shows on your profile." }.into()));
                if let Some(me) = st.me.as_ref().map(|m| m.id.clone()) {
                    if let Ok(list) = st.api.my_groups(&me).await {
                        send(Update::MyGroups(list));
                    }
                    // Your profile's Represented Group card.
                    let group = st.api.represented_group(&me).await.ok().flatten();
                    send(Update::Represented { user_id: me, group });
                }
            }
            Err(e) => report(st, e, "Couldn't change which group you represent", send).await,
        },
        Command::AddFavorite { kind, thing_id } => {
            let groups = match st.api.favorite_groups().await {
                Ok(g) => g,
                Err(e) => return report(st, e, "Couldn't load your favorite groups", send).await,
            };
            let Some(group) = groups.iter().find(|g| g.kind == kind.api_name()) else {
                return send(Update::Problem("You have no favorite group for that yet.".into()));
            };
            match st.api.add_favorite(kind, &thing_id, &group.name).await {
                Ok(_) => {
                    send(Update::Done(format!("Added to {}.", if group.display_name.is_empty() { &group.name } else { &group.display_name })));
                    load_favorites(st, send).await;
                }
                // A full group comes back as an error from VRChat; show what it said.
                Err(e) => report(st, e, "Couldn't add the favorite", send).await,
            }
        }
        Command::RemoveFavorite { favorite_id } => match st.api.remove_favorite(&favorite_id).await {
            Ok(()) => {
                send(Update::Done("Removed from favorites.".into()));
                load_favorites(st, send).await;
            }
            Err(e) => report(st, e, "Couldn't remove the favorite", send).await,
        },
        Command::ImportFavorites { kind, ids } => {
            let groups = match st.api.favorite_groups().await {
                Ok(g) => g,
                Err(e) => return report(st, e, "Couldn't load your favorite groups", send).await,
            };
            let names: Vec<String> = groups.iter().filter(|g| g.kind == kind.api_name()).map(|g| g.name.clone()).collect();
            if names.is_empty() {
                return send(Update::Problem("You have no favorite group for that yet.".into()));
            }
            let (mut added, mut failed) = (0, 0);
            // Fill the groups in order; VRChat refuses a favorite once a group is full.
            let mut group = 0;
            for (i, id) in ids.iter().enumerate() {
                send(Update::Busy(format!("Adding {} of {}…", i + 1, ids.len())));
                loop {
                    match st.api.add_favorite(kind, id, &names[group]).await {
                        Ok(_) => {
                            added += 1;
                            break;
                        }
                        Err(ApiError::Unauthorized(_)) => return session_expired(st, send).await,
                        Err(_) if group + 1 < names.len() => group += 1,
                        Err(_) => {
                            failed += 1;
                            break;
                        }
                    }
                }
            }
            send(Update::Done(format!("Import finished: {added} added, {failed} not added (already a favorite, or your groups are full).")));
            load_favorites(st, send).await;
        }
        Command::LoadMyAvatars => match st.api.my_avatars().await {
            Ok(list) => send(Update::MyAvatars(list)),
            Err(e) => report(st, e, "Couldn't load your avatars", send).await,
        },
        Command::SelectAvatar { avatar_id } => match st.api.select_avatar(&avatar_id).await {
            Ok(()) => {
                send(Update::Done("Avatar changed.".into()));
                send(Update::AvatarWorn { avatar_id });
            }
            Err(e) => report(st, e, "Couldn't change your avatar", send).await,
        },
        Command::LoadWorld { world_id } => match st.api.world_with_json(&world_id).await {
            Ok((w, json)) => {
                st.world_names.insert(w.id.clone(), w.name.clone());
                let packages = w.unity_packages.clone();
                send(Update::WorldInfo(Box::new(w)));
                send(Update::Json { id: world_id.clone(), json });
                // Download size of the newest build for each platform (UI-DATA-06).
                let mut sizes = Vec::new();
                for (key, word) in [("standalonewindows", "PC"), ("android", "Android"), ("ios", "iOS")] {
                    let newest = packages.iter().filter(|p| p.platform == key).filter_map(|p| crate::api::file_ref(&p.asset_url)).max_by_key(|(_, v)| *v);
                    let Some((file, version)) = newest else { continue };
                    let size = match st.file_sizes.get(&(file.clone(), version)) {
                        Some(s) => Some(*s),
                        None => st.api.file_size(&file, version).await.ok().flatten(),
                    };
                    if let Some(size) = size {
                        st.file_sizes.insert((file, version), size);
                        sizes.push((word.to_string(), size));
                    }
                }
                if !sizes.is_empty() {
                    send(Update::WorldSizes { world_id, sizes });
                }
            }
            Err(e) => report(st, e, "Couldn't load that world", send).await,
        },
        Command::LoadAvatar { avatar_id } => match st.api.avatar_with_json(&avatar_id).await {
            Ok((a, json)) => {
                send(Update::AvatarInfo(Box::new(a)));
                send(Update::Json { id: avatar_id, json });
            }
            Err(e) => report(st, e, "Couldn't load that avatar's details", send).await,
        },
        Command::LoadUserTab { user_id, tab } => {
            let items = load_user_tab(st, &user_id, tab).await.map_err(|e| e.to_string());
            send(Update::UserTab { user_id, tab, items });
        }
        Command::LoadWorldBrief { world_id } => {
            if let Ok(w) = st.api.world(&world_id).await {
                st.world_names.insert(w.id.clone(), w.name.clone());
                send(Update::WorldBrief(Box::new(w)));
            }
        }
        Command::LoadGroupName { group_id } => {
            let name = st.api.group(&group_id).await.ok().map(|g| g.name).filter(|n| !n.is_empty());
            send(Update::GroupName { group_id, name });
        }
        Command::LoadInstanceInfo { location } => {
            if let Ok(mut info) = st.api.instance(&location).await {
                info.location = location;
                send(Update::InstanceInfo(Box::new(info)));
            }
        }
        Command::Unfriend { user_id } => match st.api.unfriend(&user_id).await {
            Ok(()) => {
                send(Update::Done("Removed from your friends.".into()));
                refresh_friends(st, send).await;
            }
            Err(e) => report(st, e, "Couldn't remove that friend", send).await,
        },
        Command::BulkUnfriend { user_ids } => {
            let total = user_ids.len();
            let mut failed = 0;
            for (i, id) in user_ids.iter().enumerate() {
                if st.api.unfriend(id).await.is_err() {
                    failed += 1;
                }
                send(Update::Progress { what: "Unfriending".into(), done: i + 1, total });
                let_clicks_through(st, send).await;
            }
            send(Update::Done(if failed == 0 { format!("Removed {total} friends.") } else { format!("Removed {} friends; {failed} couldn't be removed.", total - failed) }));
            refresh_friends(st, send).await;
        }
        Command::UpdateProfile { changes } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            crate::applog::info(&format!("profile update: {}", changes.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()));
            match st.api.update_me(&me, &changes).await {
                Ok(user) => {
                    let user = Box::new(user);
                    st.me = Some(user.clone());
                    send(Update::Me(user));
                    send(Update::Done("Profile saved.".into()));
                }
                Err(e) => report(st, e, "Couldn't save your profile", send).await,
            }
        }
        Command::UpdatePublicProfile { changes } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            crate::applog::info(&format!("profile page update: {}", changes.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()));
            match st.api.update_public_profile(&me, &changes).await {
                Ok(profile) => {
                    // Show the saved bio straight away.
                    if let Ok((mut user, _)) = st.api.user_with_json(&me).await {
                        merge_profile(&mut user, &profile);
                        send(Update::UserProfile(Box::new(user)));
                    }
                    send(Update::PublicProfile { user_id: me, profile: Box::new(profile) });
                    send(Update::Done("Profile saved.".into()));
                }
                Err(e) => report(st, e, "Couldn't save your profile", send).await,
            }
        }
        Command::SearchGroups { query } => match st.api.search_groups(query.trim(), 50).await {
            Ok(groups) => send(Update::GroupResults { query, groups }),
            Err(e) => report(st, e, "Group search failed", send).await,
        },
        Command::LoadModerations => match st.api.player_moderations().await {
            Ok(list) => send(Update::Moderations(list)),
            Err(e) => report(st, e, "Couldn't load your blocks and mutes", send).await,
        },
        Command::Unmoderate { user_id, kind } => match st.api.unmoderate(&user_id, &kind).await {
            Ok(()) => {
                send(Update::Done("Undone.".into()));
                if let Ok(list) = st.api.player_moderations().await {
                    send(Update::Moderations(list));
                }
            }
            Err(e) => report(st, e, "Couldn't undo that", send).await,
        },
        Command::UpdateFavoriteGroup { kind, name, display_name, visibility } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.update_favorite_group(kind.api_name(), &name, &me, display_name.as_deref(), visibility.as_deref()).await {
                Ok(()) => {
                    send(Update::Done("Favorite group saved.".into()));
                    load_favorites(st, send).await;
                }
                Err(e) => report(st, e, "Couldn't change the favorite group", send).await,
            }
        }
        Command::LoadUserBriefs { user_ids } => {
            let total = user_ids.len();
            for (i, id) in user_ids.iter().enumerate() {
                if let Ok(u) = st.api.user(id).await {
                    send(Update::UserBrief(Box::new(u)));
                }
                if total > 3 {
                    send(Update::Progress { what: "Loading profiles".into(), done: i + 1, total });
                }
                let_clicks_through(st, send).await;
            }
        }
        Command::LoadMutualCounts { user_ids } => {
            let total = user_ids.len();
            for (i, id) in user_ids.iter().enumerate() {
                if let Ok(m) = st.api.mutual_friends(id).await {
                    send(Update::MutualCount { user_id: id.clone(), count: m.len() });
                }
                send(Update::Progress { what: "Loading mutual friends".into(), done: i + 1, total });
                let_clicks_through(st, send).await;
            }
        }
        Command::SetUserNote { user_id, note } => match st.api.set_user_note(&user_id, note.trim()).await {
            Ok(()) => send(Update::Done("VRChat note saved.".into())),
            Err(e) => report(st, e, "Couldn't save the note on VRChat", send).await,
        },
        Command::SetFavoriteGroup { kind, thing_id, group } => {
            let existing = match st.api.favorites(kind).await {
                Ok(list) => list.into_iter().find(|f| f.favorite_id == thing_id),
                Err(e) => return report(st, e, "Couldn't load your favorites", send).await,
            };
            if existing.as_ref().is_some_and(|f| group.as_ref().is_some_and(|g| f.tags.contains(g))) {
                return;
            }
            if let Some(f) = existing {
                if let Err(e) = st.api.remove_favorite(&f.id).await {
                    return report(st, e, "Couldn't change the favorite", send).await;
                }
            }
            match group {
                Some(g) => match st.api.add_favorite(kind, &thing_id, &g).await {
                    Ok(_) => send(Update::Done("Favorite saved.".into())),
                    // A full group comes back as an error from VRChat; show what it said.
                    Err(e) => report(st, e, "Couldn't add the favorite", send).await,
                },
                None => send(Update::Done("Removed from favorites.".into())),
            }
            load_favorites(st, send).await;
        }
        Command::CreateInstance { world_id, access, region } => {
            let Some(owner) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.create_instance(&world_id, access, &region, &owner).await {
                Ok(inst) if !inst.location.is_empty() => send(Update::InstanceCreated { location: inst.location }),
                Ok(_) => send(Update::Problem("VRChat created the instance but didn't say where it is.".into())),
                Err(e) => report(st, e, "Couldn't start a new instance", send).await,
            }
        }
        Command::LoadPictures { requests, urgent } => {
            for req in requests {
                if !req.url.is_empty() && st.pictures_requested.insert(req.clone()) {
                    let _ = st.pictures.send((req, urgent));
                }
            }
        }
        Command::LoadUser { user_id } => match st.api.user_with_json(&user_id).await {
            Ok((mut user, json)) => {
                // Show what's here now; the bio and links follow from the profile page.
                send(Update::UserProfile(Box::new(user.clone())));
                let as_self = st.me.as_ref().is_some_and(|m| m.id == user_id);
                // The JSON tab shows both responses: the user record and the profile page.
                let mut both = serde_json::Map::new();
                both.insert("user".into(), json);
                match st.api.public_profile_with_json(&user_id, as_self).await {
                    Ok((profile, profile_json)) => {
                        merge_profile(&mut user, &profile);
                        both.insert("profile".into(), profile_json);
                        send(Update::PublicProfile { user_id: user_id.clone(), profile: Box::new(profile) });
                        send(Update::UserProfile(Box::new(user)));
                    }
                    Err(e) => crate::applog::warn(&format!("profile page for {user_id}: {e}")),
                }
                send(Update::Json { id: user_id.clone(), json: serde_json::Value::Object(both) });
                let group = st.api.represented_group(&user_id).await.ok().flatten();
                send(Update::Represented { user_id, group });
            }
            Err(e) => report(st, e, "Couldn't load that profile", send).await,
        },
    }
}

async fn load_group(st: &mut State, group_id: &str, send: &impl Fn(Update)) {
    let started = std::time::Instant::now();
    // One request for the group itself (the JSON tab and the typed record come from the
    // same answer), shown at once; the rest follows together.
    let json = match st.api.group_json(group_id).await {
        Ok(j) => j,
        Err(e) => return report(st, e, "Couldn't load that group", send).await,
    };
    let group: crate::api::Group = serde_json::from_value(json.clone()).unwrap_or_default();
    let permissions: Vec<String> = json
        .pointer("/myMember/permissions")
        .and_then(|p| p.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    // Bans and join requests are for members with rights; anyone else is always refused.
    let member = json.get("myMember").is_some_and(|m| !m.is_null());
    let first = GroupDetail { group: group.clone(), json: json.clone(), permissions: permissions.clone(), ..GroupDetail::default() };
    send(Update::GroupDetail(Box::new(first)));

    let api = &st.api;
    let gallery = json.pointer("/galleries/0/id").and_then(|v| v.as_str()).map(str::to_string);
    let (posts, members, bans, announcement, roles, photos, events, requests) = tokio::join!(
        async { api.group_posts(group_id).await.unwrap_or_default() },
        async { api.group_members(group_id, 0).await.unwrap_or_default() },
        async { if member { all_bans(api, group_id).await } else { None } },
        async { api.group_announcement(group_id).await.ok().flatten() },
        async { api.group_roles(group_id).await.unwrap_or_default() },
        async {
            match &gallery {
                Some(g) => api.group_gallery_images(group_id, g).await.unwrap_or_default(),
                None => Vec::new(),
            }
        },
        async { api.group_events(group_id).await.unwrap_or_default() },
        async {
            if crate::api::has_permission(&permissions, "group-members-manage") { api.group_join_requests(group_id).await.ok() } else { None }
        },
    );
    crate::applog::info(&format!("group {group_id} loaded in {:.1}s", started.elapsed().as_secs_f32()));
    send(Update::GroupDetail(Box::new(GroupDetail { group, posts, members, bans, json, announcement, roles, photos, permissions, events, requests })));
}

/// Does one group admin action; the answer is what to tell the user.
async fn group_admin(api: &ApiClient, group_id: &str, action: GroupAction) -> Result<String, ApiError> {
    Ok(match action {
        GroupAction::UpdateInfo(changes) => {
            api.update_group(group_id, &changes).await?;
            "Group info saved.".into()
        }
        GroupAction::SetPicture { banner, path } => {
            let png = tokio::task::spawn_blocking(move || picture_as_png(&path)).await.map_err(|e| ApiError::Decode(e.to_string()))?.map_err(ApiError::Decode)?;
            let file_id = api.upload_image(png, if banner { "gallery" } else { "icon" }).await?;
            let key = if banner { "bannerId" } else { "iconId" };
            api.update_group(group_id, &serde_json::json!({ key: file_id })).await?;
            if banner { "Banner changed." } else { "Icon changed." }.into()
        }
        GroupAction::Announce { title, text, notify } => {
            api.create_group_announcement(group_id, &title, &text, notify).await?;
            "Announcement posted.".into()
        }
        GroupAction::RemoveAnnouncement => {
            api.delete_group_announcement(group_id).await?;
            "Announcement removed.".into()
        }
        GroupAction::Post { title, text, visibility, notify } => {
            api.create_group_post(group_id, &title, &text, &visibility, notify).await?;
            "Posted.".into()
        }
        GroupAction::DeletePost { post_id } => {
            api.delete_group_post(group_id, &post_id).await?;
            "Post deleted.".into()
        }
        GroupAction::CreateEvent(event) => {
            api.create_group_event(group_id, &event).await?;
            "Event created.".into()
        }
        GroupAction::DeleteEvent { event_id } => {
            api.delete_group_event(group_id, &event_id).await?;
            "Event deleted.".into()
        }
        GroupAction::SaveRole { role_id, role } => {
            api.save_group_role(group_id, &role_id, &role).await?;
            if role_id.is_empty() { "Role created." } else { "Role saved." }.into()
        }
        GroupAction::DeleteRole { role_id } => {
            api.delete_group_role(group_id, &role_id).await?;
            "Role deleted.".into()
        }
        GroupAction::SetMemberRole { user_id, role_id, on } => {
            api.set_group_member_role(group_id, &user_id, &role_id, on).await?;
            if on { "Role given." } else { "Role taken away." }.into()
        }
        GroupAction::Kick { user_id } => {
            api.kick_group_member(group_id, &user_id).await?;
            "Removed from the group.".into()
        }
        GroupAction::AnswerJoinRequest { user_id, accept, block } => {
            api.answer_group_join_request(group_id, &user_id, accept, block).await?;
            match (accept, block) {
                (true, _) => "Request accepted.",
                (false, true) => "Request rejected and blocked.",
                (false, false) => "Request rejected.",
            }
            .into()
        }
    })
}

/// Reads a picture file (PNG, JPEG or WebP) and turns it into the PNG VRChat takes.
fn picture_as_png(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let img = image::open(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| format!("couldn't make a PNG: {e}"))?;
    Ok(out.into_inner())
}

/// Copies what now lives only on the profile page into the user record VRC-LC shows.
fn merge_profile(user: &mut crate::api::LimitedUser, profile: &crate::api::PublicProfile) {
    user.bio = profile.bio.clone();
    user.bio_links = profile.bio_links.clone();
    if !profile.pronouns.is_empty() {
        user.pronouns = profile.pronouns.clone();
    }
    let codes = profile.language_codes();
    if !codes.is_empty() {
        user.tags.retain(|t| !t.starts_with("language_"));
        user.tags.extend(codes.into_iter().map(|c| format!("language_{c}")));
    }
}

/// The whole ban list, or `None` if you can't see it.
async fn all_bans(api: &ApiClient, group_id: &str) -> Option<Vec<GroupMember>> {
    let mut all = Vec::new();
    loop {
        let page = api.group_bans(group_id, all.len()).await.ok()?;
        let done = page.len() < 100;
        all.extend(page);
        if done || all.len() >= 5000 {
            return Some(all);
        }
    }
}

async fn load_user_tab(st: &mut State, user_id: &str, tab: UserTab) -> Result<Vec<TabItem>, ApiError> {
    Ok(match tab {
        UserTab::Groups => st
            .api
            .user_groups(user_id)
            .await?
            .into_iter()
            .map(|g| TabItem {
                section: if g.owner_id == user_id { "own".into() } else { String::new() },
                detail: format!("{} members", g.member_count),
                id: g.group_id,
                name: g.name,
                picture_url: g.icon_url,
                status: String::new(),
            })
            .collect(),
        UserTab::Worlds => st
            .api
            .user_worlds(user_id)
            .await?
            .into_iter()
            .map(|w| TabItem { detail: format!("{} people now", w.occupants), id: w.id, name: w.name, picture_url: w.thumbnail_image_url, ..Default::default() })
            .collect(),
        UserTab::FavoriteWorlds => st
            .api
            .user_favorite_worlds(user_id)
            .await?
            .into_iter()
            .map(|w| TabItem {
                detail: format!("{} people now", w.occupants),
                section: w.favorite_group,
                id: w.id,
                name: w.name,
                picture_url: w.thumbnail_image_url,
                status: String::new(),
            })
            .collect(),
        UserTab::Avatars => st
            .api
            .user_avatars(user_id)
            .await?
            .into_iter()
            .map(|a| TabItem { detail: a.release_status, id: a.id, name: a.name, picture_url: a.thumbnail_image_url, ..Default::default() })
            .collect(),
        UserTab::MutualFriends => st
            .api
            .mutual_friends(user_id)
            .await?
            .into_iter()
            .map(|m| TabItem { detail: m.status_description, id: m.id, name: m.display_name, picture_url: m.icon_url, status: m.status, section: String::new() })
            .collect(),
    })
}

async fn load_favorites(st: &mut State, send: &impl Fn(Update)) {
    let groups = st.api.favorite_groups().await;
    let friends = st.api.favorites(FavoriteKind::Friend).await;
    let worlds = st.api.favorite_worlds().await;
    let avatars = st.api.favorite_avatars().await;
    match (groups, friends, worlds, avatars) {
        (Ok(groups), Ok(friends), Ok(worlds), Ok(avatars)) => {
            let limits = st.api.favorite_limits().await.map(|l| l.max_favorites_per_group).unwrap_or_default();
            send(Update::Favorites(Box::new(FavoritesView { groups, friends, worlds, avatars, limits })));
        }
        (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (.., Err(e)) => report(st, e, "Couldn't load favorites", send).await,
    }
}

/// Shows an error, or signs out if the session ended.
async fn report(st: &mut State, e: ApiError, what: &str, send: &impl Fn(Update)) {
    match e {
        ApiError::Unauthorized(_) => session_expired(st, send).await,
        e => send(Update::Problem(format!("{what}: {e}"))),
    }
}

async fn signed_in(st: &mut State, user: Box<CurrentUser>, send: &impl Fn(Update)) {
    st.pending_two_factor.clear();
    st.me = Some(user.clone());
    let storage = match st.store.save(&st.api.session_tokens()).await {
        Ok(()) => st.store.describe(),
        Err(e) => {
            send(Update::Problem(format!("You're signed in, but the sign-in couldn't be saved: {e}")));
            "nowhere (you'll sign in again next time)"
        }
    };
    send(Update::SignedIn { user, storage });
    refresh_friends(st, send).await;
    start_pipeline(st);
}

/// How often the friends list is reloaded in the background (see the main loop).
const RESYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
#[cfg(not(test))]
const FRIENDS_RETRY: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(test)]
const FRIENDS_RETRY: std::time::Duration = std::time::Duration::from_millis(200);

/// Reloads the groups you belong to in the background; problems only go to the log.
async fn reload_my_groups(st: &mut State, send: &impl Fn(Update)) {
    let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
    match st.api.my_groups(&me).await {
        Ok(list) => send(Update::MyGroups(list)),
        Err(e) => crate::applog::warn(&format!("reloading your groups: {e}")),
    }
}

async fn refresh_friends(st: &mut State, send: &impl Fn(Update)) {
    send(Update::Busy("Loading friends…".into()));
    load_friends(st, send, false).await;
}

/// Loads the whole friends list. `quiet`: a background re-sync, so problems only go to the
/// log (a short outage shouldn't pop up an error every few minutes).
async fn load_friends(st: &mut State, send: &impl Fn(Update), quiet: bool) {
    let online = st.api.friends(false).await;
    let offline = st.api.friends(true).await;
    st.friends_failed = !matches!((&online, &offline), (Ok(_), Ok(_)));
    match (online, offline) {
        (Ok(on), Ok(off)) => {
            let snapshot: Vec<FriendSnapshot> = on
                .iter()
                .chain(off.iter())
                .map(|u| FriendSnapshot { user_id: u.id.clone(), display_name: u.display_name.clone(), trust_rank: u.trust_rank().to_string() })
                .collect();
            st.friends = Friends::from_lists(on, off);
            if let Some(h) = &mut st.history {
                match h.record_friend_snapshot(Local::now().naive_local(), &snapshot) {
                    Ok(log) if !log.is_empty() => send(Update::FriendLog(log)),
                    Ok(_) => {}
                    Err(e) => send(Update::Problem(format!("Couldn't save the friend log: {e}"))),
                }
            }
            look_up_worlds(st).await;
            send(Update::Friends(views(st)));
        }
        (Err(ApiError::Unauthorized(_)), _) | (_, Err(ApiError::Unauthorized(_))) => session_expired(st, send).await,
        (Err(e), _) | (_, Err(e)) if quiet => crate::applog::warn(&format!("friends re-sync: {e}")),
        (Err(e), _) | (_, Err(e)) => send(Update::Problem(format!("Couldn't load friends: {e}"))),
    }
}

/// Fetches names for worlds friends are in that we don't know yet.
async fn look_up_worlds(st: &mut State) {
    let wanted: HashSet<String> = st
        .friends
        .sorted()
        .iter()
        .filter_map(|f| match &f.presence {
            Presence::InGame { location } => Location::parse(location).map(|l| l.world_id),
            _ => None,
        })
        .filter(|id| !st.world_names.contains_key(id))
        .take(WORLD_LOOKUPS_PER_REFRESH)
        .collect();
    for id in wanted {
        if let Ok(world) = st.api.world(&id).await {
            st.world_names.insert(id, world.name);
        }
    }
}

fn views(st: &State) -> Vec<FriendView> {
    st.friends
        .sorted()
        .into_iter()
        .map(|f| {
            let world_name = match &f.presence {
                Presence::InGame { location } => Location::parse(location).and_then(|l| st.world_names.get(&l.world_id).cloned()),
                _ => None,
            };
            FriendView { friend: f.clone(), world_name }
        })
        .collect()
}

fn start_pipeline(st: &mut State) {
    stop_pipeline(st);
    let Some(token) = st.api.session_tokens().auth else { return };
    let (tx, rx) = mpsc::channel(256);
    let handle = tokio::spawn(pipeline::run(st.pipeline_config.clone(), token, tx));
    st.pipeline = Some((handle, rx));
    st.pipeline_was_connected = false;
}

fn stop_pipeline(st: &mut State) {
    if let Some((handle, _)) = st.pipeline.take() {
        handle.abort();
    }
}

/// Sends the connection health if it changed.
fn report_health(st: &mut State, send: &impl Fn(Update)) {
    if let Some((ok, detail)) = st.api.reachability() {
        st.health.servers = Some(ok);
        st.health.servers_detail = detail;
    }
    if st.pipeline.is_none() && st.health.live {
        st.health.live = false;
        st.health.live_since = Some(Local::now().naive_local());
        st.health.live_detail = "signed out".into();
    }
    if st.health != st.health_sent {
        st.health_sent = st.health.clone();
        send(Update::Health(st.health.clone()));
    }
}

async fn handle_pipeline(st: &mut State, ev: PipelineEvent, send: &impl Fn(Update)) {
    st.health.live_events += 1;
    match &ev {
        PipelineEvent::Connected => {
            crate::applog::info(if st.pipeline_was_connected { "live updates: reconnected" } else { "live updates: connected" });
            st.health.live = true;
            st.health.live_since = Some(Local::now().naive_local());
            st.health.live_detail.clear();
        }
        PipelineEvent::Disconnected { reason } => {
            crate::applog::warn(&format!("live updates: disconnected ({reason}); reconnecting"));
            st.health.live = false;
            st.health.live_since = Some(Local::now().naive_local());
            st.health.live_detail = reason.clone();
        }
        _ => {}
    }
    match &ev {
        // After a reconnect we may have missed events; reload the list. The first
        // connection follows a fresh load, so skip that one.
        PipelineEvent::Connected => {
            if std::mem::replace(&mut st.pipeline_was_connected, true) {
                refresh_friends(st, send).await;
                reload_my_groups(st, send).await;
            }
        }
        PipelineEvent::GroupsChanged { kind } => {
            crate::applog::info(&format!("live updates: {kind}; reloading your groups"));
            reload_my_groups(st, send).await;
        }
        PipelineEvent::Notification(n) => send(Update::Notification(n.clone())),
        PipelineEvent::UserUpdate => {
            if let Ok(Login::SignedIn(me)) = st.api.current_user().await {
                crate::applog::info(&format!("your profile changed on VRChat: status {:?} {:?}", me.status, me.status_description));
                st.me = Some(me.clone());
                send(Update::Me(me));
            }
        }
        _ => {
            let changes = st.friends.apply_all(&ev);
            let any = !changes.is_empty();
            for change in changes {
                if let FriendChange::CameOnline { location, .. } | FriendChange::Moved { location, .. } = &change {
                    if let Some(loc) = Location::parse(location) {
                        if !st.world_names.contains_key(&loc.world_id) {
                            if let Ok(w) = st.api.world(&loc.world_id).await {
                                st.world_names.insert(loc.world_id, w.name);
                            }
                        }
                    }
                }
                let time = Local::now().naive_local();
                if let Some(h) = &mut st.history {
                    let _ = h.record_friend_change(time, &change);
                }
                send(Update::FriendChange { time, change });
            }
            if any {
                send(Update::Friends(views(st)));
            }
        }
    }
}

async fn pipeline_stopped(st: &mut State, send: &impl Fn(Update)) {
    let Some((handle, _)) = st.pipeline.take() else { return };
    if let Ok(PipelineStop::Unauthorized) = handle.await {
        session_expired(st, send).await;
    }
}

async fn session_expired(st: &mut State, send: &impl Fn(Update)) {
    stop_pipeline(st);
    st.friends_failed = false;
    let _ = st.store.clear().await;
    st.friends = Friends::default();
    send(Update::Friends(Vec::new()));
    send(Update::SignedOut { message: Some("Your VRChat session ended. Please sign in again.".into()) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::SessionTokens;
    use futures_util::SinkExt;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn restores_session_loads_friends_and_follows_pipeline() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user/friends"))
            .and(query_param("offline", "false"))
            // Loaded once at sign-in; the first pipeline connection doesn't reload it.
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "usr_a", "displayName": "Ann", "location": "wrld_1:5~region(eu)" }
            ])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user/friends"))
            .and(query_param("offline", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "usr_b", "displayName": "Bo", "location": "offline" }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds/wrld_1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "wrld_1", "name": "Cozy Cabin" })))
            .expect(1) // looked up once, then cached
            .mount(&server)
            .await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let online = r#"{"type":"friend-online","content":"{\"userId\":\"usr_b\",\"location\":\"wrld_1:9\"}"}"#;
            ws.send(Message::Text(online.into())).await.unwrap();
            while ws.next().await.is_some() {}
        });

        let store = SecretStore::memory();
        store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
        let config = AccountConfig {
            api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
            pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
            history_path: None,
            picture_cache: None,
        };
        let updates = Arc::new(Mutex::new(Vec::new()));
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let sink = updates.clone();
        let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));

        // Wait until Bo shows up as online through the pipeline.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let done = updates.lock().unwrap().iter().any(|u| matches!(u, Update::FriendChange { change: FriendChange::CameOnline { name, .. }, .. } if name == "Bo"));
            if done {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "no pipeline update: {:#?}", updates.lock().unwrap());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(cmd_tx);
        task.await.unwrap();

        let updates = updates.lock().unwrap();
        assert!(updates.iter().any(|u| matches!(u, Update::SignedIn { user, .. } if user.display_name == "Me")));
        let Some(Update::Friends(last)) = updates.iter().rev().find(|u| matches!(u, Update::Friends(_))) else { panic!("no friends update") };
        let names: Vec<_> = last.iter().map(|v| (v.friend.user.display_name.as_str(), v.world_name.as_deref())).collect();
        assert_eq!(names, [("Ann", Some("Cozy Cabin")), ("Bo", Some("Cozy Cabin"))]);
    }

    #[tokio::test]
    async fn failed_friends_load_is_retried_soon() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
            .mount(&server)
            .await;
        // VRChat has a hiccup on the first load, then answers.
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user/friends"))
            .and(query_param("offline", "false"))
            .respond_with(ResponseTemplate::new(502))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user/friends"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "usr_a", "displayName": "Ann", "location": "offline" }])))
            .mount(&server)
            .await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while ws.next().await.is_some() {}
        });
        let store = SecretStore::memory();
        store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
        let config = AccountConfig {
            api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
            pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
            history_path: None,
            picture_cache: None,
        };
        let updates = Arc::new(Mutex::new(Vec::new()));
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let sink = updates.clone();
        let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let done = updates.lock().unwrap().iter().any(|u| matches!(u, Update::Friends(list) if list.len() == 1));
            if done {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "friends never loaded: {:#?}", updates.lock().unwrap());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(cmd_tx);
        task.await.unwrap();
        assert!(updates.lock().unwrap().iter().any(|u| matches!(u, Update::Problem(p) if p.contains("Couldn't load friends"))));
    }

    #[tokio::test]
    async fn expired_saved_session_asks_to_sign_in_and_forgets_it() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "error": { "message": "Missing Credentials" } })))
            .mount(&server)
            .await;
        let store = SecretStore::memory();
        store.save(&SessionTokens { auth: Some("old".into()), two_factor_auth: None }).await.unwrap();
        let updates = Arc::new(Mutex::new(Vec::new()));
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        drop(cmd_tx); // run restores, then stops because there are no commands
        let sink = updates.clone();
        let config = AccountConfig {
            api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
            pipeline: PipelineConfig::default(),
            history_path: None,
            picture_cache: None,
        };
        run(config, store.clone(), cmd_rx, move |u| sink.lock().unwrap().push(u)).await;
        assert!(matches!(updates.lock().unwrap().last(), Some(Update::SignedOut { message: Some(m) }) if m.contains("expired")));
        assert_eq!(store.load().await.unwrap(), None);
    }

    use futures_util::StreamExt;
}
