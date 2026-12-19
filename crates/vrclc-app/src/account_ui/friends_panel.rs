//! The friends list in the right panel.

use super::*;

pub(crate) fn show_friends(ui: &MainWindow) {
    let Some(wanted) = with_state(|st| {
        let list = &st.friends;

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
        wanted
    }) else {
        return;
    };
    if let Some((online, total)) = with_state(|st| {
        (st.friends.iter().filter(|v| matches!(v.friend.presence, Presence::InGame { .. })).count(), st.friends.len())
    }) {
        ui.set_friends_tab_title(format!("Friends ({online}/{total})").into());
    }
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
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

/// The Groups tab of the right panel: your groups, drawn like friends (UI-DET-GROUP-01).
pub(crate) fn show_my_groups(ui: &MainWindow) {
    let mut wanted = Vec::new();
    let rows: Vec<FriendRow> = with_state(|st| {
        st.my_groups
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let mut place = format!("{}.{} · {} members", g.short_code, g.discriminator, thousands(g.member_count as u64));
                if g.is_representing {
                    place.push_str(" · on your profile");
                }
                let icon = if g.icon_url.is_empty() { None } else { st.pictures.get(&picture_key(&g.icon_url, ICON_PX)).cloned() };
                if icon.is_none() && !g.icon_url.is_empty() {
                    wanted.push(PictureRequest { url: g.icon_url.clone(), size: ICON_PX });
                }
                FriendRow {
                    index: i as i32,
                    key: "group".into(),
                    name: g.name.clone().into(),
                    initial: lists::initial(&g.name),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    place: place.into(),
                    ..Default::default()
                }
            })
            .collect()
    })
    .unwrap_or_default();
    ui.set_my_groups(ModelRc::new(VecModel::from(rows)));
    if !wanted.is_empty() {
        send(Command::LoadPictures { requests: wanted, urgent: false });
    }
}
