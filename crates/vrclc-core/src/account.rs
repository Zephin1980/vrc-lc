//! The signed-in account: one async task that owns the API client, the saved sign-in,
//! the friends list and the pipeline connection. Frontends send [`Command`]s and receive
//! [`Update`]s; they never call the API directly.

use std::collections::{HashMap, HashSet};

use chrono::{Local, NaiveDateTime};
use tokio::sync::mpsc;

mod favorites;
mod friends;
mod groups;
mod live;
mod bulk;
mod loads;
#[cfg(test)]
mod tests;

use friends::{load_friends, refresh_friends, views};
use groups::{load_group, reload_my_groups};
use live::{handle_pipeline, pipeline_stopped, report_health, start_pipeline, stop_pipeline};

use crate::api::{
    ApiClient, ApiConfig, ApiError, Avatar, CurrentUser, Favorite, FavoriteGroup, FavoriteKind, FavoritedThing, Group, GroupMember, GroupPost,
    LimitedUser, LimitedWorld, Login, MessageKind, MyGroup, NewInstanceAccess, SavedMessage, Status, TwoFactorMethod, World,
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
    /// Who can see you're a member: "visible", "friends" or "hidden".
    SetMembershipVisibility { group_id: String, visibility: String },
    /// Subscribe to a group's posts and/or its event announcements (`None`: unchanged).
    SetGroupSubscriptions { group_id: String, posts: Option<bool>, events: Option<bool> },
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
    /// A group's name (`None`: VRChat wouldn't say) and icon address ("" for none).
    GroupName { group_id: String, name: Option<String>, icon: String },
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
    /// Shared with loads running in the background (`loads`).
    api: std::sync::Arc<ApiClient>,
    /// Where background loads send their results.
    out: loads::Out,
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
    /// Keeps the picture fetcher running for as long as the loop does.
    _pictures: mpsc::UnboundedSender<(crate::images::PictureRequest, bool)>,
    health: Health,
    /// The health last sent to the frontend.
    health_sent: Health,
    /// Download sizes already looked up, by (file, version).
    file_sizes: HashMap<(String, u32), u64>,
    /// Loads and long jobs under way (see `loads::InFlight`).
    in_flight: loads::InFlightSet,
    /// Commands from the app.
    inbox: mpsc::Receiver<Command>,
}

/// Logs when the account loop spent long on one thing: commands behind it (clicks
/// included) waited that long to start.
fn busy_note(started: std::time::Instant, what: &str) {
    let took = started.elapsed();
    if took > std::time::Duration::from_millis(500) {
        crate::applog::info(&format!("slow: account loop busy {:.1}s with {what}", took.as_secs_f32()));
    }
}

/// A command's name for the log (no details: they may hold messages or IDs).
fn command_name(cmd: &Command) -> String {
    let debug = format!("{cmd:?}");
    debug.split([' ', '{', '(']).next().unwrap_or("").to_string()
}

/// Runs until `commands` is closed. `send` delivers updates to the frontend.
pub async fn run(config: AccountConfig, store: SecretStore, mut commands: mpsc::Receiver<Command>, send: impl Fn(Update) + Send + Sync + 'static) {
    let send = std::sync::Arc::new(send);
    let api = match ApiClient::new(config.api) {
        Ok(api) => api,
        Err(e) => return (*send)(Update::Problem(e.to_string())),
    };
    let history = config.history_path.as_deref().and_then(|p| History::open(p).ok());
    let (pictures, picture_requests) = mpsc::unbounded_channel();
    let (picture_done, mut pictures_done) = mpsc::unbounded_channel();
    tokio::spawn(crate::images::run_fetcher(api.picture_fetcher(config.picture_cache), picture_requests, picture_done));
    // Pictures go around the account loop both ways: it's busy for seconds at sign-in (and
    // whenever a request waits its turn), and pictures, even ones on disk, waited with it.
    {
        let send = send.clone();
        tokio::spawn(async move {
            while let Some(done) = pictures_done.recv().await {
                send(Update::Picture(done));
            }
        });
    }
    let (inbox_tx, inbox) = mpsc::channel(64);
    {
        let pictures = pictures.clone();
        tokio::spawn(async move {
            // Each picture is asked for once.
            let mut requested = HashSet::new();
            while let Some(cmd) = commands.recv().await {
                match cmd {
                    Command::LoadPictures { requests, urgent } => {
                        for req in requests {
                            if !req.url.is_empty() && requested.insert(req.clone()) {
                                let _ = pictures.send((req, urgent));
                            }
                        }
                    }
                    // Everything else waits for the loop; closing ends it.
                    other => {
                        if inbox_tx.send(other).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    let send = move |u: Update| send(u);
    let (back_tx, mut back) = mpsc::unbounded_channel();
    let mut st = State {
        api: std::sync::Arc::new(api),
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
        _pictures: pictures,
        health: Health::default(),
        health_sent: Health::default(),
        file_sizes: HashMap::new(),
        inbox,
        in_flight: Default::default(),
        out: loads::Out(back_tx),
    };

    restore(&mut st, &send).await;

    // A safety net under the live connection: reload the friends list now and then, in
    // case events were missed.
    let mut resync = tokio::time::interval_at(tokio::time::Instant::now() + RESYNC_EVERY, RESYNC_EVERY);
    resync.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut retry_armed = false;
    loop {
        // Wait for a command, or a pipeline event while connected.
        let event = async {
            match &mut st.pipeline {
                Some((_, rx)) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            cmd = st.inbox.recv() => match cmd {
                Some(cmd) => {
                    let (started, what) = (std::time::Instant::now(), command_name(&cmd));
                    handle_command(&mut st, cmd, &send).await;
                    busy_note(started, &what);
                }
                None => break,
            },
            Some(b) = back.recv() => match b {
                loads::Back::Update(u) => send(u),
                loads::Back::Failed(e, what) => report(&mut st, e, what, &send).await,
                loads::Back::Learn(f) => f(&mut st),
                loads::Back::Then(cmd) => handle_command(&mut st, cmd, &send).await,
                loads::Back::WorldNames(names) => {
                    st.world_names.extend(names);
                    send(Update::Friends(views(&st)));
                }
            },
            _ = resync.tick() => {
                retry_armed = false;
                if st.me.is_some() && st.pipeline.is_some() {
                    let started = std::time::Instant::now();
                    load_friends(&mut st, &send, true).await;
                    reload_my_groups(&mut st, &send).await;
                    busy_note(started, "the friends re-sync");
                } else {
                    st.friends_failed = false;
                }
            }
            ev = event => match ev {
                Some(ev) => {
                    let started = std::time::Instant::now();
                    handle_pipeline(&mut st, ev, &send).await;
                    busy_note(started, "a live update");
                }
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
    // Read-only loads run side by side in the background.
    let cmd = match loads::spawn(st, cmd) {
        Ok(()) => return,
        Err(cmd) => cmd,
    };
    // So do jobs that make many requests.
    let cmd = match bulk::spawn(st, cmd) {
        Ok(()) => return,
        Err(cmd) => cmd,
    };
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
        // Pictures are handled before the loop (see `run`); started in the background by
        // `loads::spawn` and `bulk::spawn` above: none of these get here.
        Command::LoadPictures { .. }
        | Command::LoadUserBriefs { .. }
        | Command::LoadMutualCounts { .. }
        | Command::BulkUnfriend { .. }
        | Command::LoadUser { .. }
        | Command::LoadWorld { .. }
        | Command::LoadAvatar { .. }
        | Command::LoadUserTab { .. }
        | Command::LoadWorldBrief { .. }
        | Command::LoadGroupName { .. }
        | Command::LoadInstanceInfo { .. }
        | Command::LoadGroup { .. }
        | Command::LoadMemberRoles { .. }
        | Command::LoadMoreMembers { .. }
        | Command::Search { .. }
        | Command::SearchGroups { .. } => {}
        // Groups: see groups.rs.
        c @ (Command::LoadMyGroups
        | Command::GroupAdmin { .. }
        | Command::BanFromGroup { .. }
        | Command::UnbanFromGroup { .. }
        | Command::ImportBans { .. }
        | Command::GroupMembership { .. }
        | Command::RepresentGroup { .. }
        | Command::SetMembershipVisibility { .. }
        | Command::SetGroupSubscriptions { .. }) => groups::handle(st, c, send).await,
        // Favorites: see favorites.rs.
        c @ (Command::LoadFavorites
        | Command::AddFavorite { .. }
        | Command::RemoveFavorite { .. }
        | Command::ImportFavorites { .. }
        | Command::LoadMyAvatars
        | Command::SelectAvatar { .. }
        | Command::UpdateFavoriteGroup { .. }
        | Command::SetFavoriteGroup { .. }) => favorites::handle(st, c, send).await,
        // Friends: see friends.rs.
        c @ (Command::RefreshFriends
        | Command::InviteMyself { .. }
        | Command::InviteFriend { .. }
        | Command::RequestInvite { .. }
        | Command::SendFriendRequest { .. }
        | Command::LoadNotifications
        | Command::AcceptFriendRequest { .. }
        | Command::RespondNotification { .. }
        | Command::DeleteNotification { .. }
        | Command::HideNotification { .. }
        | Command::LoadSavedMessages
        | Command::SetSavedMessage { .. }
        | Command::Unfriend { .. }
        | Command::LoadModerations
        | Command::Unmoderate { .. }
        | Command::SetUserNote { .. }
        | Command::CreateInstance { .. }) => friends::handle(st, c, send).await,
    }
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











async fn session_expired(st: &mut State, send: &impl Fn(Update)) {
    stop_pipeline(st);
    st.friends_failed = false;
    let _ = st.store.clear().await;
    st.friends = Friends::default();
    send(Update::Friends(Vec::new()));
    send(Update::SignedOut { message: Some("Your VRChat session ended. Please sign in again.".into()) });
}
