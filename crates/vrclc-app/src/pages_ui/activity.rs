//! Feed, Friends Locations and Game Log.

use super::*;

// ------------------------------------------------------------------ Feed

pub(super) fn feed(ui: &MainWindow) {
    let types = ui.global::<Pages>().get_feed_types();
    let on = |i: usize| slint::Model::row_data(&types, i).unwrap_or(false);
    let all = on(0);
    let q = query("feed");
    let fav = with_p(|p| p.favorites_only.contains("feed"));
    let rows = with_state(|st| {
        let feed = logged("feed", st.history.as_ref().map(|h| h.recent_friend_feed(5000)));
        feed.into_iter()
            .filter_map(|(time, c)| {
                let (kind, idx, user_id, who, detail) = match &c {
                    FriendChange::Moved { user_id, name, location } => ("GPS", 1, user_id, name, place(st, location)),
                    FriendChange::CameOnline { user_id, name, location } => ("Online", 2, user_id, name, place(st, location)),
                    FriendChange::WentOffline { user_id, name } => ("Offline", 3, user_id, name, String::new()),
                    FriendChange::StatusChanged { user_id, name, status, description } => {
                        let label = Status::from_api(status).map(Status::label).unwrap_or(status.as_str());
                        ("Status", 4, user_id, name, if description.is_empty() { label.to_string() } else { format!("{label} · {description}") })
                    }
                    FriendChange::AvatarChanged { user_id, name, .. } => ("Avatar", 5, user_id, name, "Changed avatar".to_string()),
                    FriendChange::BioChanged { user_id, name, bio } => ("Bio", 6, user_id, name, bio.replace('\n', " ")),
                    _ => return None,
                };
                if !(all || on(idx)) || (fav && !favorite_friend(st, user_id)) || !in_range("feed", Some(time)) || !matches(&q, &[who, &detail]) {
                    return None;
                }
                Some(Row {
                    keys: vec![time_key(Some(time)), t(kind), t(who), t(&detail)],
                    cells: vec![text(fmt_dt(Some(time))), pill(kind), name(who.clone()), text(detail.clone())],
                    dim: false,
                    payload: Payload::Person { id: user_id.clone(), name: who.clone() },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "feed", &[col("Date", 120.0, true), col("Type", 90.0, true), col("User", 200.0, true), stretch("Detail", 200.0, false)], rows, 0);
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
