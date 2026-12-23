//! A group's page.

use super::*;

/// The group page's membership button for your status (`membershipStatus`) and the group's
/// join setting: (label, action) with action 1 join, 2 leave, 3 take back a request.
pub(super) fn membership_button(status: &str, member: bool, owner: bool, join_state: &str) -> (&'static str, i32) {
    match status {
        _ if owner => ("", 0), // owners can't leave their own group
        "member" => ("Leave group", 2),
        _ if member => ("Leave group", 2),
        "requested" => ("Cancel request", 3),
        "invited" => ("Accept invite", 1),
        "banned" | "userblocked" => ("", 0),
        _ => match join_state {
            "open" => ("Join group", 1),
            "request" => ("Request to join", 1),
            _ => ("", 0),
        },
    }
}

/// The group's view plus its member and ban rows (turned into lists by the caller).
pub(super) fn group_view(st: &UiState, wanted: &mut Vec<Want>) -> GroupView {
    let Some(d) = &st.group else { return GroupView::default() };
    let g = &d.group;
    let mine = st.my_groups.iter().find(|m| m.group_id == g.id);
    let banner_url = if g.banner_url.is_empty() { mine.map(|m| m.banner_url.clone()).unwrap_or_default() } else { g.banner_url.clone() };
    let icon_url = if g.icon_url.is_empty() { mine.map(|m| m.icon_url.clone()).unwrap_or_default() } else { g.icon_url.clone() };
    let banner = picture(st, &banner_url, PICTURE_PX, wanted);
    let icon = picture(st, &icon_url, ICON_PX, wanted);
    let mut chips = vec![chip(if g.privacy == "private" { "Private" } else { "Public" }, NEUTRAL, 4)];
    let join = match g.join_state.as_str() {
        "open" => "Open",
        "request" => "Request",
        "invite" => "Invite",
        "closed" => "Closed",
        _ => "",
    };
    if !join.is_empty() {
        chips.push(chip(join, NEUTRAL, 0));
    }
    if mine.is_some() {
        chips.push(chip("Joined", rgb(0x4ade80), 0));
    }
    let languages = g.languages.iter().map(|l| language_name(l)).collect::<Vec<_>>().join(" · ");
    let info = vec![
        pair("Short code", if g.short_code.is_empty() { String::new() } else { format!("{}.{}", g.short_code, g.discriminator) }),
        pair("Members", thousands(g.member_count as u64)),
        pair("Online members", thousands(g.online_member_count as u64)),
        pair("Created", if g.created_at.is_empty() { String::new() } else { iso_ago(&g.created_at) }),
    ];
    let (visits, last) = st.history.as_ref().and_then(|h| h.group_stats(&g.id).ok()).unwrap_or((0, None));
    let local = vec![pair("Last visited", last.map(|t| format!("{} ago", ago(t))).unwrap_or_default()), pair("Join count", if visits > 0 { visits.to_string() } else { String::new() })];
    let mut member = Vec::new();
    if let Some(m) = d.json.get("myMember").filter(|m| !m.is_null()) {
        let text = |k: &str| m.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        member.push(pair("Visibility", match text("visibility").as_str() {
            "visible" => "Everyone".to_string(),
            "friends" => "Friends".to_string(),
            "hidden" => "Hidden".to_string(),
            other => other.to_string(),
        }));
        member.push(pair("Joined at", iso_ago(&text("joinedAt"))));
        let roles: Vec<String> = m
            .get("roleIds")
            .and_then(|r| r.as_array())
            .map(|a| a.iter().filter_map(|id| id.as_str()).filter_map(|id| d.roles.iter().find(|r| r.id == id).map(|r| r.name.clone())).collect())
            .unwrap_or_default();
        member.push(pair("Roles", roles.join(", ")));
    }
    let owner = st
        .friends
        .iter()
        .find(|v| v.friend.user.id == g.owner_id)
        .map(|v| v.friend.user.display_name.clone())
        .or_else(|| st.me.as_ref().filter(|m| m.id == g.owner_id).map(|m| m.display_name.clone()))
        .unwrap_or_default();
    let posts: Vec<ResultRow> = d
        .posts
        .iter()
        .map(|p| {
            let date = chrono::DateTime::parse_from_rfc3339(&p.created_at).map(|t| t.format("%b %-d").to_string()).unwrap_or_default();
            let title = if p.title.is_empty() { "Post".to_string() } else { p.title.clone() };
            ResultRow { title: format!("{date} · {title}").to_uppercase().into(), detail: p.text.clone().into() }
        })
        .collect();
    let photos: Vec<Tile> = d
        .photos
        .iter()
        .take(60)
        .enumerate()
        .map(|(i, url)| {
            let pic = picture(st, url, THUMB_PX, wanted);
            Tile { has_picture: pic.is_some(), picture: pic.unwrap_or_default(), col: (i % 3) as i32, row: (i / 3) as i32, ..Default::default() }
        })
        .collect();
    let photo_rows = d.photos.len().min(60).div_ceil(3) as i32;
    let announcement = d.announcement.as_ref().map(|a| if a.title.is_empty() { a.text.clone() } else { format!("{}\n\n{}", a.title, a.text) }).unwrap_or_default();
    let links: Vec<SharedString> = g.links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
    let is_owner = st.me.as_ref().is_some_and(|m| m.id == g.owner_id);
    let status = d.json.get("membershipStatus").and_then(|x| x.as_str()).unwrap_or("");
    let (join_label, join_action) = membership_button(status, mine.is_some(), is_owner, &g.join_state);
    let tab = with_d(|dd| dd.tab);
    let view = GroupView {
        open: true,
        name: g.name.clone().into(),
        code: format!("{}.{}", g.short_code, g.discriminator).into(),
        stats: format!("{} members · {} online now", thousands(g.member_count as u64), thousands(g.online_member_count as u64)).into(),
        description: g.description.clone().into(),
        representing: mine.is_some_and(|m| m.is_representing),
        can_represent: mine.is_some_and(|m| m.can_represent()),
        visibility: mine.map(|m| visibility_index(&m.member_visibility)).unwrap_or(0),
        posts_subscribed: subscribed(&d.json, POSTS_FIELD),
        events_subscribed: subscribed(&d.json, EVENTS_FIELD),
        is_member: mine.is_some(),
        posts: ModelRc::new(VecModel::from(posts)),
        more_members: st.more_members,
        can_moderate: d.bans.is_some(),
        has_banner: banner.is_some(),
        banner: banner.unwrap_or_default(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        facts: SharedString::new(),
        rules: g.rules.clone().into(),
        links: ModelRc::new(VecModel::from(links)),
        owner: owner.into(),
        is_owner: st.me.as_ref().is_some_and(|m| m.id == g.owner_id),
        join_label: join_label.into(),
        join_action,
        chips: ModelRc::new(VecModel::from(chips)),
        languages: languages.into(),
        info: ModelRc::new(VecModel::from(info)),
        local: ModelRc::new(VecModel::from(local)),
        member: ModelRc::new(VecModel::from(member)),
        announcement: announcement.into(),
        photos: ModelRc::new(VecModel::from(photos)),
        photo_rows,
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(Some(&d.json).filter(|j| !j.is_null())) } else { Vec::new() })),
    };
    view
}

/// VRChat's membership visibility names, in the order the group page's choices list them.
pub(crate) const VISIBILITIES: [&str; 3] = ["visible", "friends", "hidden"];

/// Where a membership visibility sits in the group page's choices (unknown reads as Everyone).
/// Where your subscriptions sit in the group's `myMember` record.
pub(crate) const POSTS_FIELD: &str = "isSubscribedToAnnouncements";
pub(crate) const EVENTS_FIELD: &str = "isSubscribedToEventAnnouncements";

/// One of your subscriptions to the group (VRChat subscribes members by default).
fn subscribed(group_json: &serde_json::Value, field: &str) -> bool {
    group_json.get("myMember").and_then(|m| m.get(field)).and_then(|x| x.as_bool()).unwrap_or(true)
}

pub(crate) fn visibility_index(v: &str) -> i32 {
    VISIBILITIES.iter().position(|x| *x == v).unwrap_or(0) as i32
}
