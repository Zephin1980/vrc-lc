//! Feed, Friends Locations and Game Log.

use super::*;

// ------------------------------------------------------------------ Feed

pub(super) fn feed(ui: &MainWindow) {
    let types = ui.global::<Pages>().get_feed_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("feed");
    let fav = with_p(|p| p.favorites_only.contains("feed"));
    let mut wanted = Vec::new();
    let mut commands = Vec::new();
    let rows = with_state(|st| {
        let feed = logged("feed", st.history.as_ref().map(|h| h.recent_friend_feed(5000)));
        let near = Neighbours::of(&feed);
        feed.iter()
            .enumerate()
            .filter_map(|(i, (time, c))| {
                let time = *time;
                let (kind, idx, user_id, who, detail) = match c {
                    FriendChange::Moved { user_id, name, location } => ("GPS", 1, user_id, name, place(st, location)),
                    FriendChange::CameOnline { user_id, name, location } => ("Online", 2, user_id, name, place(st, location)),
                    FriendChange::WentOffline { user_id, name } => ("Offline", 3, user_id, name, String::new()),
                    FriendChange::StatusChanged { user_id, name, status, description } => ("Status", 4, user_id, name, status_words(status, description)),
                    FriendChange::AvatarChanged { user_id, name, .. } => ("Avatar", 5, user_id, name, "Changed avatar".to_string()),
                    FriendChange::BioChanged { user_id, name, bio } => ("Bio", 6, user_id, name, bio.replace('\n', " ")),
                    _ => return None,
                };
                if !(all || on(idx)) || (fav && !favorite_friend(st, user_id)) || !in_range("feed", Some(time)) || !matches(&q, &[who, &detail]) {
                    return None;
                }
                // Stays the same as newer entries arrive above it.
                let key = format!("{}|{user_id}|{kind}", time.and_utc().timestamp());
                let more = is_open("feed", &key).then(|| feed_more(st, &feed, &near, i, &mut wanted, &mut commands));
                Some(Row {
                    keys: vec![time_key(Some(time)), t(kind), t(who), t(&detail)],
                    cells: vec![text(fmt_dt(Some(time))), pill(kind), name(who.clone()), text(detail.clone())],
                    dim: false,
                    expand: Some(Expand { key, more }),
                    payload: Payload::Person { id: user_id.clone(), name: who.clone() },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "feed", &[col("Date", 120.0, true), col("Type", 90.0, true), col("User", 200.0, true), stretch("Detail", 200.0, false)], rows, 0);
    finish(wanted);
    for c in commands {
        send(c);
    }
}

fn status_words(status: &str, description: &str) -> String {
    let label = Status::from_api(status).map(Status::label).unwrap_or(status);
    if description.is_empty() { label.to_string() } else { format!("{label} · {description}") }
}

/// For each feed entry (newest first), the same person's nearby entries: the next newer one
/// of any kind, and the previous older place, status, bio, avatar and coming online.
#[derive(Default)]
struct Neighbours {
    newer: Vec<Option<usize>>,
    older_place: Vec<Option<usize>>,
    older_status: Vec<Option<usize>>,
    older_bio: Vec<Option<usize>>,
    older_avatar: Vec<Option<usize>>,
    /// For an Offline entry: when they came online (with no offline in between).
    online_since: Vec<Option<usize>>,
}

impl Neighbours {
    fn of(feed: &[(NaiveDateTime, FriendChange)]) -> Self {
        let n = feed.len();
        let mut me = Neighbours { newer: vec![None; n], older_place: vec![None; n], older_status: vec![None; n], older_bio: vec![None; n], older_avatar: vec![None; n], online_since: vec![None; n] };
        let mut last: HashMap<&str, usize> = HashMap::new();
        for (i, (_, c)) in feed.iter().enumerate() {
            let id = change_user(c);
            me.newer[i] = last.get(id).copied();
            last.insert(id, i);
        }
        let (mut place, mut status, mut bio, mut avatar, mut online): (HashMap<&str, usize>, HashMap<&str, usize>, HashMap<&str, usize>, HashMap<&str, usize>, HashMap<&str, usize>) = Default::default();
        for (i, (_, c)) in feed.iter().enumerate().rev() {
            let id = change_user(c);
            me.older_place[i] = place.get(id).copied();
            me.older_status[i] = status.get(id).copied();
            me.older_bio[i] = bio.get(id).copied();
            me.older_avatar[i] = avatar.get(id).copied();
            match c {
                FriendChange::Moved { .. } => {
                    place.insert(id, i);
                }
                FriendChange::CameOnline { .. } => {
                    place.insert(id, i);
                    online.insert(id, i);
                }
                FriendChange::WentOffline { .. } => me.online_since[i] = online.remove(id),
                FriendChange::StatusChanged { .. } => {
                    status.insert(id, i);
                }
                FriendChange::BioChanged { .. } => {
                    bio.insert(id, i);
                }
                FriendChange::AvatarChanged { .. } => {
                    avatar.insert(id, i);
                }
                _ => {}
            }
        }
        me
    }
}

fn change_user(c: &FriendChange) -> &str {
    match c {
        FriendChange::CameOnline { user_id, .. }
        | FriendChange::WentOffline { user_id, .. }
        | FriendChange::Moved { user_id, .. }
        | FriendChange::StatusChanged { user_id, .. }
        | FriendChange::Added { user_id, .. }
        | FriendChange::Removed { user_id, .. }
        | FriendChange::AvatarChanged { user_id, .. }
        | FriendChange::BioChanged { user_id, .. } => user_id,
    }
}

fn between(from: NaiveDateTime, to: NaiveDateTime) -> String {
    duration_words((to - from).num_minutes().max(0))
}

/// What an open Feed row shows under it (UI-PAGE-FEED-01).
fn feed_more(
    st: &UiState,
    feed: &[(NaiveDateTime, FriendChange)],
    near: &Neighbours,
    i: usize,
    wanted: &mut Vec<PictureRequest>,
    commands: &mut Vec<Command>,
) -> (String, Option<Image>) {
    let (time, c) = &feed[i];
    let newer = near.newer[i].map(|j| &feed[j]);
    let mut lines = Vec::new();
    let mut picture_out = None;
    match c {
        FriendChange::Moved { user_id, location, .. } | FriendChange::CameOnline { user_id, location, .. } => {
            lines.push(place(st, location));
            match newer {
                Some((t2, c2)) => {
                    let then = match c2 {
                        FriendChange::WentOffline { .. } => " (until they went offline)",
                        FriendChange::Moved { .. } | FriendChange::CameOnline { .. } => " (until they moved on)",
                        _ => "",
                    };
                    if matches!(c2, FriendChange::WentOffline { .. } | FriendChange::Moved { .. } | FriendChange::CameOnline { .. }) {
                        lines.push(format!("Stayed {}{then}", between(*time, *t2)));
                    }
                }
                None => {
                    let here = st.friends.iter().any(|v| v.friend.user.id == *user_id && matches!(&v.friend.presence, Presence::InGame { location: l } if l == location));
                    if here {
                        lines.push(format!("Still there, for {} so far", between(*time, Local::now().naive_local())));
                    }
                }
            }
            if let Some(j) = near.older_place[i] {
                if let (t0, FriendChange::Moved { location: before, .. } | FriendChange::CameOnline { location: before, .. }) = &feed[j] {
                    lines.push(format!("Before: {} ({} earlier)", place(st, before), between(*t0, *time)));
                }
            }
            if let Some(l) = Location::parse(location) {
                match st.world_briefs.get(&l.world_id) {
                    Some(w) => picture_out = picture(st, &w.thumbnail_image_url, THUMB_PX, wanted),
                    None => commands.push(Command::LoadWorldBrief { world_id: l.world_id.clone() }),
                }
            }
        }
        FriendChange::WentOffline { .. } => match near.online_since[i] {
            Some(j) => lines.push(format!("Online for {} (since {})", between(feed[j].0, *time), fmt_dt(Some(feed[j].0)))),
            None => lines.push("When they came online isn't in the feed.".into()),
        },
        FriendChange::StatusChanged { status, description, .. } => {
            lines.push(status_words(status, description));
            if let Some((t0, FriendChange::StatusChanged { status: s0, description: d0, .. })) = near.older_status[i].map(|j| &feed[j]) {
                lines.push(format!("Before: {} (set {} earlier)", status_words(s0, d0), between(*t0, *time)));
            }
        }
        FriendChange::AvatarChanged { picture: url, .. } => {
            picture_out = picture(st, url, THUMB_PX, wanted);
            lines.push("Their new avatar.".into());
            if let Some((t0, _)) = near.older_avatar[i].map(|j| &feed[j]) {
                lines.push(format!("Previous change: {} earlier", between(*t0, *time)));
            }
        }
        FriendChange::BioChanged { bio, .. } => {
            lines.push(bio.clone());
            if let Some((_, FriendChange::BioChanged { bio: b0, .. })) = near.older_bio[i].map(|j| &feed[j]) {
                lines.push(format!("\nBefore:\n{b0}"));
            }
        }
        _ => {}
    }
    (lines.join("\n"), picture_out)
}

// ------------------------------------------------------------------ Friends Locations

pub(super) fn locations(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_loc_filter();
    let q = query("locations");
    let mut wanted = Vec::new();
    let (cards, payloads) = with_state(|st| {
        let mut list: Vec<_> = st
            .friends
            .iter()
            .filter(|v| match filter {
                0 => matches!(v.friend.presence, Presence::InGame { .. }),
                1 => favorite_friend(st, &v.friend.user.id) && v.friend.presence != Presence::Offline,
                2 => v.friend.presence == Presence::Website,
                _ => v.friend.presence == Presence::Offline,
            })
            .filter(|v| matches(&q, &[&v.friend.user.display_name, &v.friend.user.status_description, v.world_name.as_deref().unwrap_or("")]))
            .collect();
        list.sort_by_key(|v| v.friend.user.display_name.to_lowercase());
        let mut cards = Vec::new();
        let mut payloads = Vec::new();
        for v in list {
            let u = &v.friend.user;
            let icon = picture(st, u.icon_url(), ICON_PX, &mut wanted);
            let bg = picture(st, &u.banner_url, PICTURE_PX, &mut wanted);
            let place = match &v.friend.presence {
                Presence::InGame { location } => place_text(location, v.world_name.as_deref()),
                Presence::Website => u.platform_name().to_string(),
                Presence::Offline => "Offline".into(),
            };
            cards.push(LocationCard {
                name: u.display_name.clone().into(),
                status: if v.friend.presence == Presence::Offline { "offline".into() } else { u.status.clone().into() },
                note: u.status_description.clone().into(),
                place: place.into(),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                initial: initial(&u.display_name),
                has_background: bg.is_some(),
                background: bg.unwrap_or_default(),
            });
            payloads.push(Payload::Person { id: u.id.clone(), name: u.display_name.clone() });
        }
        (cards, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.loc_payloads = payloads);
    ui.global::<Pages>().set_loc_cards(ModelRc::new(VecModel::from(cards)));
    finish(wanted);
}

// ------------------------------------------------------------------ Game Log

pub(super) fn game_log(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    if g.get_game_table() {
        return game_log_table(ui);
    }
    let types = g.get_game_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("gamelog");
    let fav = with_p(|p| p.favorites_only.contains("gamelog"));
    let collapsed = with_p(|p| p.collapsed_game.clone());
    let (lines, payloads) = with_state(|st| {
        let rows = logged("game log", st.history.as_ref().map(|h| h.game_log(NaiveDateTime::MIN, 5000)));
        let friends: HashSet<&str> = st.friends.iter().map(|v| v.friend.user.id.as_str()).collect();
        let mut lines: Vec<GameLine> = Vec::new();
        let mut payloads = Vec::new();
        let mut current: Option<i64> = None;
        let mut header_at = 0usize;
        let (mut joined, mut friends_n, mut videos) = (HashSet::new(), HashSet::new(), 0);
        let flush = |lines: &mut Vec<GameLine>, at: usize, joined: &HashSet<String>, f: &HashSet<String>, v: usize| {
            if let Some(h) = lines.get_mut(at) {
                h.counts = format!("{} people · {} friends · {} videos", joined.len(), f.len(), v).into();
            }
        };
        for r in rows {
            let kind_id = match r.kind.as_str() {
                "player_joined" => 1,
                "player_left" => 2,
                _ => 3,
            };
            if !(all || on(kind_id)) || !in_range("gamelog", r.time) {
                continue;
            }
            if fav && !favorite_friend(st, &r.user_id) {
                continue;
            }
            let label = if kind_id == 3 { r.detail.clone() } else { r.name.clone() };
            if !matches(&q, &[&label, &r.world_name]) {
                continue;
            }
            if current != Some(r.instance_id) {
                flush(&mut lines, header_at, &joined, &friends_n, videos);
                joined.clear();
                friends_n.clear();
                videos = 0;
                current = Some(r.instance_id);
                header_at = lines.len();
                let access = Location::parse(&r.location).map(|l| l.access.to_string()).unwrap_or_default();
                let key = r.instance_id.to_string();
                lines.push(GameLine {
                    header: true,
                    key: key.as_str().into(),
                    collapsed: collapsed.contains(&key),
                    title: format!("{} · {access}", if r.world_name.is_empty() { "Unknown world" } else { &r.world_name }).into(),
                    time: fmt_full(r.joined_at).into(),
                    ..Default::default()
                });
                payloads.push(Payload::World { id: Location::parse(&r.location).map(|l| l.world_id).unwrap_or_default(), name: r.world_name.clone() });
            }
            if kind_id == 1 {
                joined.insert(r.user_id.clone());
                if friends.contains(r.user_id.as_str()) {
                    friends_n.insert(r.user_id.clone());
                }
            }
            if kind_id == 3 {
                videos += 1;
            }
            if collapsed.contains(&r.instance_id.to_string()) {
                continue;
            }
            lines.push(GameLine {
                time: fmt_dt(r.time).into(),
                kind: ["", "Player joined", "Player left", "Video play"][kind_id].into(),
                kind_id: kind_id as i32 - 1,
                name: label.as_str().into(),
                friend: friends.contains(r.user_id.as_str()),
                ..Default::default()
            });
            payloads.push(if kind_id == 3 { Payload::Video(r.detail.clone()) } else { Payload::Person { id: r.user_id.clone(), name: r.name.clone() } });
        }
        flush(&mut lines, header_at, &joined, &friends_n, videos);
        (lines, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.game_payloads = payloads);
    g.set_game_lines(ModelRc::new(VecModel::from(lines)));
}

/// The Game Log as one flat, sortable table (UI-PAGE-GAMELOG-01).
fn game_log_table(ui: &MainWindow) {
    let types = ui.global::<Pages>().get_game_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("gamelog");
    let fav = with_p(|p| p.favorites_only.contains("gamelog"));
    let rows = with_state(|st| {
        let rows = logged("game log", st.history.as_ref().map(|h| h.game_log(NaiveDateTime::MIN, 5000)));
        let friends: HashSet<&str> = st.friends.iter().map(|v| v.friend.user.id.as_str()).collect();
        rows.into_iter()
            .filter_map(|r| {
                let kind_id = match r.kind.as_str() {
                    "player_joined" => 1,
                    "player_left" => 2,
                    _ => 3,
                };
                if !(all || on(kind_id)) || !in_range("gamelog", r.time) || (fav && !favorite_friend(st, &r.user_id)) {
                    return None;
                }
                let label = if kind_id == 3 { r.detail.clone() } else { r.name.clone() };
                if !matches(&q, &[&label, &r.world_name]) {
                    return None;
                }
                let kind = ["", "Player joined", "Player left", "Video play"][kind_id];
                let access = Location::parse(&r.location).map(|l| l.access.to_string()).unwrap_or_default();
                let world = if r.world_name.is_empty() { "Unknown world".to_string() } else { format!("{} · {access}", r.world_name) };
                let friend = friends.contains(r.user_id.as_str());
                Some(Row {
                    keys: vec![time_key(r.time), t(kind), t(&label), n(friend as i64), t(&world)],
                    cells: vec![text(fmt_full(r.time)), pill(kind), if kind_id == 3 { text(label.clone()) } else { name(label.clone()) }, text(if friend { "Friend" } else { "" }), text(world)],
                    dim: kind_id == 2,
                    expand: None,
                    payload: if kind_id == 3 { Payload::Video(r.detail.clone()) } else { Payload::Person { id: r.user_id.clone(), name: r.name.clone() } },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let cols = [col("Date", 150.0, true), col("Type", 110.0, true), stretch("Name", 200.0, true), col("Friend", 70.0, true), stretch("World", 220.0, true)];
    show_table(ui, "gamelog", &cols, rows, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(12, min, 0).unwrap()
    }

    #[test]
    fn feed_rows_find_the_same_persons_nearby_entries() {
        let (a, b) = ("usr_a".to_string(), "usr_b".to_string());
        // Newest first, as the feed is read.
        let feed = vec![
            (at(50), FriendChange::WentOffline { user_id: a.clone(), name: "A".into() }),
            (at(40), FriendChange::Moved { user_id: b.clone(), name: "B".into(), location: "wrld_x:2".into() }),
            (at(30), FriendChange::Moved { user_id: a.clone(), name: "A".into(), location: "wrld_y:1".into() }),
            (at(10), FriendChange::CameOnline { user_id: a.clone(), name: "A".into(), location: "wrld_z:1".into() }),
        ];
        let n = Neighbours::of(&feed);
        assert_eq!(n.newer[2], Some(0), "A's move is followed by going offline, not by B's move");
        assert_eq!(n.older_place[2], Some(3), "before the move, A was where they came online");
        assert_eq!(n.online_since[0], Some(3));
        assert_eq!(n.older_place[1], None, "B has no earlier place");
        assert_eq!(between(at(10), at(50)), "40 min");
    }
}
