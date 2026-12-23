//! Loads that only read from VRChat (opening a profile, a world, a group, searching) run
//! as their own tasks, side by side, so a slow one doesn't hold up the next click. They
//! share the API client (and its pacing) and hand everything back to the account loop
//! through `Back`: updates to pass on, failures to report (a 401 there signs you out),
//! and small cache writes to apply to the loop's state.

use std::collections::HashMap;

use tokio::sync::mpsc;

use super::{merge_profile, Command, State, TabItem, Update, UserTab};
use crate::api::{ApiClient, ApiError, LabsFilter, LimitedWorld};

/// Something a background load hands back to the account loop.
pub(super) enum Back {
    Update(Update),
    Failed(ApiError, &'static str),
    Learn(Box<dyn FnOnce(&mut State) + Send>),
    /// A command to run on the loop when a background job ends (e.g. reload friends).
    Then(Command),
    /// Names of worlds friends are in, looked up in the background; the friends list is
    /// shown again with them.
    WorldNames(HashMap<String, String>),
}

/// The way back to the account loop.
#[derive(Clone)]
pub(super) struct Out(pub(super) mpsc::UnboundedSender<Back>);

impl Out {
    pub(super) fn then(&self, cmd: Command) {
        let _ = self.0.send(Back::Then(cmd));
    }

    pub(super) fn world_names(&self, names: HashMap<String, String>) {
        let _ = self.0.send(Back::WorldNames(names));
    }

    pub(super) fn send(&self, u: Update) {
        let _ = self.0.send(Back::Update(u));
    }

    fn failed(&self, e: ApiError, what: &'static str) {
        let _ = self.0.send(Back::Failed(e, what));
    }

    fn learn(&self, f: impl FnOnce(&mut State) + Send + 'static) {
        let _ = self.0.send(Back::Learn(Box::new(f)));
    }
}

/// Work under way (loads by their command, long jobs by name), so a page that redraws while
/// a load is out doesn't ask again (each redraw used to start another copy, and the copies
/// held up everything behind them). One per account loop.
pub(super) type InFlightSet = std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>;

/// One piece of work under way; it's forgotten when the work ends, however it ends.
pub(super) struct InFlight(InFlightSet, String);

impl InFlight {
    /// `None` when the same work is already under way.
    pub(super) fn start(set: &InFlightSet, key: String) -> Option<Self> {
        // `then`, not `then_some`: a marker built and dropped here would lock again and hang.
        set.lock().unwrap().insert(key.clone()).then(|| Self(set.clone(), key))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

/// What identifies a read-only load (`None` for anything else).
fn in_flight_key(cmd: &Command) -> Option<String> {
    matches!(
        cmd,
        Command::LoadUser { .. }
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
            | Command::SearchGroups { .. }
    )
    .then(|| format!("{cmd:?}"))
}

/// Runs a load in the background, keeping its in-flight mark until it ends.
/// These all come from a click, a search or a page you opened, so their requests go first.
fn go(guard: InFlight, load: impl std::future::Future<Output = ()> + Send + 'static) {
    tokio::spawn(async move {
        let _guard = guard;
        ApiClient::first(load).await;
    });
}

/// Starts `cmd` in the background if it's a read-only load; otherwise gives it back.
pub(super) fn spawn(st: &State, cmd: Command) -> Result<(), Command> {
    // The same load already under way: its answer will do for both.
    let guard = match in_flight_key(&cmd) {
        Some(key) => match InFlight::start(&st.in_flight, key) {
            Some(g) => g,
            None => return Ok(()),
        },
        None => return Err(cmd),
    };
    let api = st.api.clone();
    let out = st.out.clone();
    match cmd {
        Command::LoadUser { user_id } => {
            let as_self = st.me.as_ref().is_some_and(|m| m.id == user_id);
            go(guard, async move { user(&api, &out, user_id, as_self).await });
        }
        Command::LoadWorld { world_id } => {
            let known = st.file_sizes.clone();
            go(guard, async move { world(&api, &out, world_id, known).await });
        }
        Command::LoadAvatar { avatar_id } => {
            go(guard, async move {
                match api.avatar_with_json(&avatar_id).await {
                    Ok((a, json)) => {
                        out.send(Update::AvatarInfo(Box::new(a)));
                        out.send(Update::Json { id: avatar_id, json });
                    }
                    Err(e) => out.failed(e, "Couldn't load that avatar's details"),
                }
            });
        }
        Command::LoadUserTab { user_id, tab } => {
            let as_self = st.me.as_ref().is_some_and(|m| m.id == user_id);
            go(guard, async move {
                let items = user_tab(&api, &user_id, tab, as_self).await.map_err(|e| e.to_string());
                out.send(Update::UserTab { user_id, tab, items });
            });
        }
        Command::LoadWorldBrief { world_id } => {
            go(guard, async move {
                if let Ok(w) = api.world(&world_id).await {
                    let (id, name) = (w.id.clone(), w.name.clone());
                    out.learn(move |st| {
                        st.world_names.insert(id, name);
                    });
                    out.send(Update::WorldBrief(Box::new(w)));
                }
            });
        }
        Command::LoadGroupName { group_id } => {
            go(guard, async move {
                let g = api.group(&group_id).await.ok();
                let icon = g.as_ref().map(|g| g.icon_url.clone()).unwrap_or_default();
                let name = g.map(|g| g.name).filter(|n| !n.is_empty());
                out.send(Update::GroupName { group_id, name, icon });
            });
        }
        Command::LoadInstanceInfo { location } => {
            go(guard, async move {
                if let Ok(mut info) = api.instance(&location).await {
                    info.location = location;
                    out.send(Update::InstanceInfo(Box::new(info)));
                }
            });
        }
        Command::LoadGroup { group_id } => {
            go(guard, async move {
                let sink = out.clone();
                if let Err(e) = super::load_group(&api, &group_id, &move |u| sink.send(u)).await {
                    out.failed(e, "Couldn't load that group");
                }
            });
        }
        Command::LoadMemberRoles { group_id, user_id } => {
            go(guard, async move {
                match api.group_member_roles(&group_id, &user_id).await {
                    Ok(role_ids) => out.send(Update::MemberRoles { group_id, user_id, role_ids }),
                    Err(e) => out.failed(e, "Couldn't load that member's roles"),
                }
            });
        }
        Command::LoadMoreMembers { group_id, offset } => {
            go(guard, async move {
                match api.group_members(&group_id, offset).await {
                    Ok(members) => out.send(Update::GroupMembers { group_id, offset, members }),
                    Err(e) => out.failed(e, "Couldn't load more members"),
                }
            });
        }
        Command::Search { query, include_labs } => {
            let query = query.trim().to_string();
            if query.is_empty() {
                return Ok(());
            }
            let mine = st.my_worlds.clone();
            go(guard, async move { search(&api, &out, query, include_labs, mine).await });
        }
        Command::SearchGroups { query } => {
            go(guard, async move {
                match api.search_groups(query.trim(), 50).await {
                    Ok(groups) => out.send(Update::GroupResults { query, groups }),
                    Err(e) => out.failed(e, "Group search failed"),
                }
            });
        }
        other => return Err(other),
    }
    Ok(())
}

async fn user(api: &ApiClient, out: &Out, user_id: String, as_self: bool) {
    let started = std::time::Instant::now();
    let (mut user, json) = match api.user_with_json(&user_id).await {
        Ok(x) => x,
        Err(e) => return out.failed(e, "Couldn't load that profile"),
    };
    let first = started.elapsed();
    // Show what's here now; the bio and links follow from the profile page.
    out.send(Update::UserProfile(Box::new(user.clone())));
    // The JSON tab shows both responses: the user record and the profile page. The
    // profile page and the represented group are asked for together.
    let mut both = serde_json::Map::new();
    both.insert("user".into(), json);
    let (profile, group) = tokio::join!(api.public_profile_with_json(&user_id, as_self), api.represented_group(&user_id));
    match profile {
        Ok((profile, profile_json)) => {
            merge_profile(&mut user, &profile);
            both.insert("profile".into(), profile_json);
            out.send(Update::PublicProfile { user_id: user_id.clone(), profile: Box::new(profile) });
            out.send(Update::UserProfile(Box::new(user)));
        }
        Err(e) => crate::applog::warn(&format!("profile page for {user_id}: {e}")),
    }
    out.send(Update::Json { id: user_id.clone(), json: serde_json::Value::Object(both) });
    crate::applog::info(&format!("profile {user_id} loaded in {:.1}s (first answer {:.1}s)", started.elapsed().as_secs_f32(), first.as_secs_f32()));
    out.send(Update::Represented { user_id, group: group.ok().flatten() });
}

async fn world(api: &ApiClient, out: &Out, world_id: String, known: HashMap<(String, u32), u64>) {
    let (w, json) = match api.world_with_json(&world_id).await {
        Ok(x) => x,
        Err(e) => return out.failed(e, "Couldn't load that world"),
    };
    let (id, name) = (w.id.clone(), w.name.clone());
    out.learn(move |st| {
        st.world_names.insert(id, name);
    });
    let packages = w.unity_packages.clone();
    out.send(Update::WorldInfo(Box::new(w)));
    out.send(Update::Json { id: world_id.clone(), json });
    // Download size of the newest build for each platform (UI-DATA-06).
    let mut sizes = Vec::new();
    let mut learned = Vec::new();
    for (key, word) in [("standalonewindows", "PC"), ("android", "Android"), ("ios", "iOS")] {
        let newest = packages.iter().filter(|p| p.platform == key).filter_map(|p| crate::api::file_ref(&p.asset_url)).max_by_key(|(_, v)| *v);
        let Some((file, version)) = newest else { continue };
        let size = match known.get(&(file.clone(), version)) {
            Some(s) => Some(*s),
            None => api.file_size(&file, version).await.ok().flatten(),
        };
        if let Some(size) = size {
            learned.push(((file, version), size));
            sizes.push((word.to_string(), size));
        }
    }
    out.learn(move |st| st.file_sizes.extend(learned));
    if !sizes.is_empty() {
        out.send(Update::WorldSizes { world_id, sizes });
    }
}

async fn search(api: &ApiClient, out: &Out, query: String, include_labs: bool, mine: Option<Vec<LimitedWorld>>) {
    out.send(Update::Busy(format!("Searching for \"{query}\"…")));
    // Search only finds public worlds, so look through your own too (loaded once).
    let my_worlds = async {
        match mine {
            Some(m) => Some(m),
            None => match api.my_worlds().await {
                Ok(m) => {
                    crate::applog::info(&format!("search: found {} worlds of yours", m.len()));
                    let keep = m.clone();
                    out.learn(move |st| st.my_worlds = Some(keep));
                    Some(m)
                }
                Err(e) => {
                    crate::applog::warn(&format!("search: couldn't list your worlds: {e}"));
                    None
                }
            },
        }
    };
    let labs = async {
        match include_labs {
            true => api.search_worlds(&query, 30, LabsFilter::Only).await,
            false => Ok(Vec::new()),
        }
    };
    let (users, worlds, labs, my_worlds) = tokio::join!(api.search_users(&query, 30), api.search_worlds(&query, 30, LabsFilter::Exclude), labs, my_worlds);
    let worlds = worlds.and_then(|mut w| {
        w.extend(labs?);
        Ok(w)
    });
    match (users, worlds) {
        (Ok(users), Ok(public)) => {
            let q = query.to_lowercase();
            let mut worlds: Vec<LimitedWorld> = my_worlds.iter().flatten().filter(|w| w.name.to_lowercase().contains(&q) || w.id == query).cloned().collect();
            for w in public {
                if !worlds.iter().any(|m| m.id == w.id) {
                    worlds.push(w);
                }
            }
            out.send(Update::SearchResults { query, users, worlds })
        }
        (Err(e), _) | (_, Err(e)) => out.failed(e, "Search failed"),
    }
}

/// `as_self`: your own profile, whose Worlds and Avatars tabs list your private uploads too
/// (others only ever see the public ones).
pub(super) async fn user_tab(api: &ApiClient, user_id: &str, tab: UserTab, as_self: bool) -> Result<Vec<TabItem>, ApiError> {
    Ok(match tab {
        UserTab::Groups => api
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
        UserTab::Worlds => if as_self { api.my_worlds().await? } else { api.user_worlds(user_id).await? }
            .into_iter()
            .map(|w| TabItem {
                detail: if w.release_status == "private" { "Private".into() } else { format!("{} people now", w.occupants) },
                id: w.id,
                name: w.name,
                picture_url: w.thumbnail_image_url,
                ..Default::default()
            })
            .collect(),
        UserTab::FavoriteWorlds => api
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
        UserTab::Avatars => if as_self { api.my_avatars().await? } else { api.user_avatars(user_id).await? }
            .into_iter()
            .map(|a| TabItem { detail: a.release_status, id: a.id, name: a.name, picture_url: a.thumbnail_image_url, ..Default::default() })
            .collect(),
        UserTab::MutualFriends => api
            .mutual_friends(user_id)
            .await?
            .into_iter()
            .map(|m| TabItem { detail: m.status_description, id: m.id, name: m.display_name, picture_url: m.icon_url, status: m.status, section: String::new() })
            .collect(),
    })
}
