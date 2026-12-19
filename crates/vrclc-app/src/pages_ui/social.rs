//! Friend Log, Friend List and Moderation.

use super::*;

// ------------------------------------------------------------------ Social

pub(super) fn friend_log(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_friendlog_filter();
    let q = query("friendlog");
    let trash = ui.global::<Icons>().get_trash();
    let rows = with_state(|st| {
        let log = logged("friend log", st.history.as_ref().map(|h| h.friend_log(5000)));
        log.into_iter()
            .filter_map(|e| {
                let (kind, idx, who) = match &e.kind {
                    FriendLogKind::Renamed { from, to } => ("Display name", 1, format!("{from} → {to}")),
                    FriendLogKind::Added => ("New friend", 2, e.display_name.clone()),
                    FriendLogKind::Removed => ("Unfriend", 3, e.display_name.clone()),
                    FriendLogKind::TrustChanged { from, to } => ("Trust level", 4, format!("{}  ({from} → {to})", e.display_name)),
                };
                if (filter != 0 && filter != idx) || !matches(&q, &[&who]) {
                    return None;
                }
                Some(Row {
                    keys: vec![time_key(Some(e.time)), t(kind), t(&who), n(0)],
                    cells: vec![text(fmt_dt(Some(e.time))), pill(kind), name(who), button(trash.clone(), "Delete this entry")],
                    dim: false,
                    expand: None,
                    payload: if e.id > 0 { Payload::FriendLog(e.id) } else { Payload::Person { id: e.user_id, name: e.display_name } },
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "friendlog", &[col("Date", 120.0, true), col("Type", 130.0, true), stretch("User", 250.0, true), col("Action", 60.0, false)], rows, 0);
}

pub(super) fn friend_list(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let filter = g.get_friendlist_filter();
    let bulk_mode = g.get_bulk_mode();
    let q = query("friendlist");
    let fav = with_p(|p| p.favorites_only.contains("friendlist"));
    let bulk = with_p(|p| p.bulk.clone());
    let remove_icon = ui.global::<Icons>().get_user_minus();
    let mut wanted = Vec::new();
    let rows = with_state(|st| {
        let order: HashMap<&str, usize> = st.me.as_ref().map(|m| m.friends.iter().enumerate().map(|(i, id)| (id.as_str(), i + 1)).collect()).unwrap_or_default();
        let h = st.history.as_ref();
        st.friends
            .iter()
            .filter(|v| match filter {
                1 => matches!(v.friend.presence, Presence::InGame { .. }),
                2 => v.friend.presence == Presence::Website,
                3 => v.friend.presence == Presence::Offline,
                _ => true,
            })
            .filter(|v| !fav || favorite_friend(st, &v.friend.user.id))
            .filter(|v| matches(&q, &[&v.friend.user.display_name, &v.friend.user.status_description]))
            .map(|v| {
                let base = &v.friend.user;
                let u = st.user_cache.get(&base.id).unwrap_or(base);
                let no = order.get(base.id.as_str()).copied().unwrap_or(0);
                let icon = picture(st, base.icon_url(), ICON_PX, &mut wanted);
                let (met, last, together) = h.and_then(|h| h.friend_stats(&base.id).ok()).unwrap_or((0, None, 0));
                let mutual = st.mutual_counts.get(&base.id).copied();
                let status = if v.friend.presence == Presence::Offline { "offline" } else { base.status.as_str() };
                let langs = u.languages().join(" ").to_uppercase();
                let last_activity = iso(&u.last_activity);
                let last_login = iso(&u.last_login);
                let joined = NaiveDate::parse_from_str(&u.date_joined, "%Y-%m-%d").ok();
                let mut keys = vec![
                    n(no as i64),
                    n(0),
                    t(&base.display_name),
                    t(base.trust_rank()),
                    t(&base.status_description),
                    t(&langs),
                    n(u.bio_links.len() as i64),
                    n(met as i64),
                    n(together),
                    time_key(last),
                    n(mutual.map(|m| m as i64).unwrap_or(-1)),
                    time_key(last_activity),
                    time_key(last_login),
                    Key::Text(u.date_joined.clone()),
                    n(0),
                ];
                let mut cells = vec![
                    dim(if no > 0 { no.to_string() } else { String::new() }),
                    pic(icon),
                    name(base.display_name.clone()),
                    colored(base.trust_rank(), rank_color(base.trust_rank())),
                    status_cell(status, base.status_description.clone()),
                    dim(langs),
                    text(if u.bio_links.is_empty() { String::new() } else { u.bio_links.len().to_string() }),
                    text(if met > 0 { met.to_string() } else { String::new() }),
                    text(if together > 0 { duration_words(together) } else { String::new() }),
                    text(fmt_full(last)),
                    text(mutual.map(|m| m.to_string()).unwrap_or_default()),
                    text(fmt_full(last_activity)),
                    text(fmt_full(last_login)),
                    text(joined.map(|d| d.to_string()).unwrap_or_default()),
                    button(remove_icon.clone(), "Unfriend…"),
                ];
                if bulk_mode {
                    keys.insert(0, n(0));
                    cells.insert(0, check(bulk.contains(&base.id)));
                }
                Row { keys, cells, dim: false, expand: None, payload: Payload::Person { id: base.id.clone(), name: base.display_name.clone() } }
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let mut cols = vec![
        col("No.", 50.0, true),
        col("Avatar", 40.0, false),
        col("Display Name", 160.0, true),
        col("Rank", 110.0, true),
        col("Status", 200.0, true),
        col("Language", 90.0, true),
        col("Bio Links", 70.0, true),
        col("Join Count", 85.0, true),
        col("Time Together", 110.0, true),
        col("Last Seen", 150.0, true),
        col("Mutual Friends", 110.0, true),
        col("Last Activity", 150.0, true),
        col("Last Login", 150.0, true),
        col("Date Joined", 100.0, true),
        col("Unfriend", 70.0, false),
    ];
    if bulk_mode {
        cols.insert(0, col("", 30.0, false));
    }
    let default_sort = if bulk_mode { 1 } else { 0 };
    show_table(ui, "friendlist", &cols, rows, default_sort);
    g.set_bulk_count(with_p(|p| p.bulk.len()) as i32);
    finish(wanted);
}

pub(super) fn moderation(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_moderation_filter();
    let q = query("moderation");
    let trash = ui.global::<Icons>().get_trash();
    let kinds = ["", "block", "mute", "unmute", "muteChat", "hideAvatar", "showAvatar"];
    let rows = with_state(|st| {
        st.moderations
            .iter()
            .filter(|m| filter == 0 || kinds.get(filter as usize).is_some_and(|k| *k == m.kind))
            .filter(|m| matches(&q, &[&m.target_display_name, &m.source_display_name]))
            .map(|m| {
                let label = match m.kind.as_str() {
                    "block" => "Block",
                    "mute" => "Mute",
                    "unmute" => "Unmute",
                    "muteChat" => "Mute chat",
                    "unmuteChat" => "Unmute chat",
                    "hideAvatar" => "Hide avatar",
                    "showAvatar" => "Show avatar",
                    "interactOff" => "Interact off",
                    "interactOn" => "Interact on",
                    k => k,
                };
                let when = iso(&m.created);
                Row {
                    keys: vec![time_key(when), t(label), t(&m.source_display_name), t(&m.target_display_name), n(0)],
                    cells: vec![text(fmt_dt(when)), pill(label), text(m.source_display_name.clone()), name(m.target_display_name.clone()), button(trash.clone(), "Undo this")],
                    dim: false,
                    expand: None,
                    payload: Payload::Moderation { user_id: m.target_user_id.clone(), kind: m.kind.clone(), name: m.target_display_name.clone() },
                }
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(ui, "moderation", &[col("Date", 120.0, true), col("Type", 120.0, true), col("Source", 180.0, true), stretch("Target", 200.0, true), col("Action", 60.0, false)], rows, 0);
}

pub(super) fn connect_social(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let weak = ui.as_weak();
    g.on_bulk_mode_changed(move |on| {
        if !on {
            with_p(|p| p.bulk.clear());
        }
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    // Two steps: review the list, then confirm the count (UI-PAGE-SOCIAL-03).
    let weak = ui.as_weak();
    g.on_bulk_unfriend(move || {
        let Some(ui) = weak.upgrade() else { return };
        let ids: Vec<String> = with_p(|p| p.bulk.iter().cloned().collect());
        if ids.is_empty() {
            return;
        }
        let names: Vec<String> = with_state(|st| ids.iter().map(|id| st.friends.iter().find(|v| v.friend.user.id == *id).map(|v| v.friend.user.display_name.clone()).unwrap_or_else(|| id.clone())).collect()).unwrap_or_default();
        let count = ids.len();
        let list = if names.len() > 40 { format!("{}, and {} more", names[..40].join(", "), names.len() - 40) } else { names.join(", ") };
        ask(&ui, &format!("Step 1 of 2: review {count} friends"), &format!("These friends are selected:\n\n{list}\n\nUntick anyone you want to keep before continuing."), "Continue", move |ui| {
            let ids = ids.clone();
            ask(
                ui,
                &format!("Step 2 of 2: unfriend {count} friends?"),
                "They'll be removed from your friends list on VRChat, one at a time. This can't be undone; you'd have to send new friend requests.",
                &format!("Unfriend {count} friends"),
                move |ui| {
                    with_p(|p| p.bulk.clear());
                    ui.global::<Pages>().set_bulk_mode(false);
                    send(Command::BulkUnfriend { user_ids: ids });
                },
            );
        });
    });
    g.on_load_mutuals(|| {
        let ids: Vec<String> = with_state(|st| st.friends.iter().map(|v| v.friend.user.id.clone()).filter(|id| !st.mutual_counts.contains_key(id)).collect()).unwrap_or_default();
        if !ids.is_empty() {
            send(Command::LoadMutualCounts { user_ids: ids });
        }
    });
    g.on_load_missing(|| {
        let ids: Vec<String> = with_state(|st| {
            let ids: Vec<String> = st
                .friends
                .iter()
                .filter(|v| v.friend.user.date_joined.is_empty() && !st.user_cache.contains_key(&v.friend.user.id))
                .map(|v| v.friend.user.id.clone())
                .collect();
            for id in &ids {
                st.user_cache_requested.insert(id.clone());
            }
            ids
        })
        .unwrap_or_default();
        if !ids.is_empty() {
            send(Command::LoadUserBriefs { user_ids: ids });
        }
    });
}
