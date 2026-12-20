//! A person's page: profile card, info, activity chart, own-profile editing, bio links.

use super::*;

/// "Most active day: Saturday · Peak hours: 21:00–01:00".
pub(super) fn activity_words(grid: &[[u32; 24]; 7]) -> String {
    let day_totals: Vec<u32> = grid.iter().map(|d| d.iter().sum()).collect();
    if day_totals.iter().all(|&t| t == 0) {
        return "No activity seen in this period yet (VRC-LC only sees what happens while it runs).".into();
    }
    let best_day = (0..7).max_by_key(|&d| day_totals[d]).unwrap_or(0);
    let hours: Vec<u32> = (0..24).map(|h| grid.iter().map(|d| d[h]).sum()).collect();
    // The best 4-hour window.
    let start = (0..24).max_by_key(|&h| (0..4).map(|k| hours[(h + k) % 24]).sum::<u32>()).unwrap_or(0);
    format!("Most active day: {} · Peak hours: {:02}:00–{:02}:00", DAYS[best_day], start, (start + 4) % 24)
}

pub(super) const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

pub(super) fn grid_values(grid: &[[u32; 24]; 7]) -> (Vec<i32>, u32) {
    let max = grid.iter().flatten().copied().max().unwrap_or(0);
    (grid.iter().flatten().map(|&m| if max == 0 { 0 } else { (m as u64 * 100 / max as u64) as i32 }).collect(), max)
}

pub(super) fn person_view(st: &UiState, tab: i32, wanted: &mut Vec<Want>) -> ProfileView {
    let Some(p) = &st.profile else { return ProfileView::default() };
    let u = &p.user;
    let is_me = st.me.as_ref().is_some_and(|m| m.id == u.id);
    let in_game = matches!(p.presence, Some(Presence::InGame { .. }));
    let (status, status_label) = match &p.presence {
        Some(Presence::Offline) => ("offline".to_string(), "Offline"),
        _ => (u.status.clone(), vrclc_core::api::Status::from_api(&u.status).map(vrclc_core::api::Status::label).unwrap_or("Offline")),
    };
    // Banner: their VRChat+ banner, else their big picture.
    let banner_url = if u.banner_url.is_empty() { u.picture_url().to_string() } else { u.banner_url.clone() };
    let banner = picture(st, &banner_url, PICTURE_PX, wanted);
    let icon = picture(st, u.icon_url(), ICON_PX, wanted);
    let mut chips = vec![chip(u.trust_rank(), rank_color(u.trust_rank()), 6)];
    if u.age_verification_status == "18+" {
        chips.push(chip("18+", rgb(0x60a5fa), 3));
    }
    match u.last_platform.as_str() {
        "standalonewindows" => chips.push(chip("PC", rgb(0x60a5fa), 1)),
        "android" => chips.push(chip("Android", rgb(0x4ade80), 2)),
        "ios" => chips.push(chip("iOS", NEUTRAL, 2)),
        _ => {}
    }
    let languages: Vec<SharedString> = u.languages().into_iter().map(|c| format!("{} ({c})", language_name(c)).into()).collect();
    let badges: Vec<slint::Image> = u.badges.iter().filter_map(|b| picture(st, &b.badge_image_url, THUMB_PX, wanted)).collect();
    // Avatar info
    let (avatar_name, avatar_detail) = if is_me {
        let current = st.me.as_ref().map(|m| m.current_avatar.clone()).unwrap_or_default();
        match st.my_avatars.iter().find(|a| a.id == current) {
            Some(a) => (a.name.clone(), if a.release_status == "public" { "Public".to_string() } else { "Private".to_string() }),
            None => ("—".to_string(), String::new()),
        }
    } else {
        ("—".to_string(), "VRChat doesn't say which avatar others wear".to_string())
    };
    let avatar_picture = picture(st, &u.current_avatar_thumbnail_image_url, THUMB_PX, wanted);
    // Represented group
    let group = st.represented.get(&u.id).cloned().flatten();
    let group_icon = group.as_ref().and_then(|g| picture(st, &g.icon_url, ICON_PX, wanted));
    let group_banner = group.as_ref().and_then(|g| picture(st, &g.banner_url, PICTURE_PX, wanted));
    // Current instance
    let loc = current_location(st, p);
    let parsed = loc.as_deref().and_then(Location::parse);
    let (mut inst_world, mut inst_thumb, mut inst_capacity) = (p.world_name.clone().unwrap_or_default(), String::new(), 0);
    if let Some(l) = &parsed {
        match st.world_briefs.get(&l.world_id) {
            Some(w) => {
                if inst_world.is_empty() {
                    inst_world = w.name.clone();
                }
                inst_thumb = w.thumbnail_image_url.clone();
                inst_capacity = w.capacity;
            }
            None => wanted.push(Want::Command(Command::LoadWorldBrief { world_id: l.world_id.clone() })),
        }
        if let Some(loc) = &loc {
            if !st.instance_infos.contains_key(loc) {
                wanted.push(Want::Command(Command::LoadInstanceInfo { location: loc.clone() }));
            }
        }
    }
    let inst_info = loc.as_ref().and_then(|l| st.instance_infos.get(l));
    let inst_access = parsed
        .as_ref()
        .map(|l| {
            let region = l.region.as_deref().map(|r| format!("{} · ", r.to_uppercase())).unwrap_or_default();
            format!("{region}{} · #{}", l.access, l.instance_name)
        })
        .unwrap_or_default();
    let inst_group = parsed.as_ref().and_then(|l| instance_group(st, l, inst_info, wanted)).unwrap_or_default();
    let friends_here = if p.presence.is_some() || is_me { instance_friends(st, p) } else { Vec::new() };
    let inst_players = match inst_info {
        Some(i) => format!("{}/{} · {} friend{}", i.user_count, i.capacity.max(inst_capacity), friends_here.len(), if friends_here.len() == 1 { "" } else { "s" }),
        None if !friends_here.is_empty() => format!("{} friend{} here", friends_here.len(), if friends_here.len() == 1 { "" } else { "s" }),
        None => String::new(),
    };
    let (inst_people, inst_rows) = person_tiles(st, &friends_here, wanted);
    let inst_picture = picture(st, &inst_thumb, THUMB_PX, wanted);
    // Stats
    let h = st.history.as_ref();
    let mut stats = Vec::new();
    if !is_me {
        if let Some((t, online)) = h.and_then(|h| h.last_presence_change(&u.id).ok().flatten()) {
            stats.push(pair(if online { "Online for" } else { "Offline for" }, ago(t)));
        }
        let (met, last) = h.and_then(|h| h.times_met(&u.id).ok()).unwrap_or((0, None));
        stats.push(pair("Last seen with you", last.map(ago).map(|a| format!("{a} ago")).unwrap_or_default()));
        stats.push(pair("Friended", h.and_then(|h| h.friended_at(&u.id).ok().flatten()).map(|t| format!("{} ago", ago(t))).unwrap_or_default()));
        stats.push(pair("Time together", h.and_then(|h| h.minutes_together(&u.id).ok()).filter(|m| *m > 0).map(duration_words).unwrap_or_default()));
        stats.push(pair("Join count", if met > 0 { met.to_string() } else { String::new() }));
    } else {
        let played: f32 = h.and_then(|h| h.daily_playtime(3650).ok()).map(|d| d.iter().map(|x| x.1).sum()).unwrap_or(0.0);
        stats.push(pair("Play time", span((played * 60.0) as i64)));
        if let Some(rec) = h.and_then(|h| h.recent_instances(1).ok()).and_then(|v| v.into_iter().next()) {
            stats.push(pair("Last in VRChat", format!("{} ago", ago(rec.joined_at))));
        }
    }
    let mut info = vec![
        pair("Last activity", iso_ago(&u.last_activity).to_string() + if u.last_activity.is_empty() { "" } else { " ago" }),
        pair("Date joined", date_ago(&u.date_joined)),
        pair("Avatar cloning", if u.allow_avatar_copying { "Enabled" } else { "Disabled" }),
    ];
    if let Some(platform) = platform_words(&u.last_platform) {
        info.push(pair("Plays on", platform));
    }
    let own = if is_me {
        let me = st.me.as_ref().expect("is_me");
        vec![pair("Avatar cloning", if me.allow_avatar_copying { "Enabled" } else { "Disabled" })]
    } else {
        Vec::new()
    };
    // The open grid tab
    let (mut tab_tiles, mut tab_rows, mut tab_message, mut tab_total) = (Vec::new(), 0, String::new(), String::new());
    if (1..=5).contains(&tab) {
        match st.user_tabs.get(&(u.id.clone(), tab)) {
            None => tab_message = "Loading…".into(),
            Some(Err(e)) => tab_message = format!("VRChat didn't share this: {e}"),
            Some(Ok(items)) => {
                let (tiles, _, rows) = tab_layout(items, tab);
                tab_total = format!("Total {}", items.len());
                if items.is_empty() {
                    tab_message = "Nothing here.".into();
                }
                tab_rows = rows;
                tab_tiles = tiles
                    .into_iter()
                    .map(|(mut t, url)| {
                        let size = if t.round { ICON_PX } else { THUMB_PX };
                        if let Some(img) = picture(st, &url, size, wanted) {
                            t.picture = img;
                            t.has_picture = true;
                        }
                        t
                    })
                    .collect();
            }
        }
    }
    // Activity
    let period = with_d(|d| d.period);
    let since = period_start(period);
    let grid = if is_me { h.and_then(|h| h.my_activity(since).ok()) } else { h.and_then(|h| h.activity_since(&u.id, since).ok()) }.unwrap_or([[0; 24]; 7]);
    let (heat, _) = grid_values(&grid);
    let active_text = activity_words(&grid);
    let (mut overlap, mut overlap_text, mut overlap_pct, mut has_overlap) = (Vec::new(), String::new(), 0.0f32, false);
    if !is_me && tab == ACTIVITY {
        let mine = h.and_then(|h| h.my_activity(since).ok()).unwrap_or([[0; 24]; 7]);
        let mut both = [[0u32; 24]; 7];
        for d in 0..7 {
            for hr in 0..24 {
                both[d][hr] = grid[d][hr].min(mine[d][hr]);
            }
        }
        let theirs: u32 = grid.iter().flatten().sum();
        let shared: u32 = both.iter().flatten().sum();
        has_overlap = theirs > 0;
        overlap_pct = if theirs > 0 { shared as f32 / theirs as f32 } else { 0.0 };
        overlap = grid_values(&both).0;
        overlap_text = if shared > 0 {
            let (d, hr) = (0..7).flat_map(|d| (0..24).map(move |h| (d, h))).max_by_key(|&(d, h)| both[d][h]).unwrap_or((0, 0));
            format!("Peak overlap: {}, {:02}:00–{:02}:00", DAYS[d], hr, (hr + 1) % 24)
        } else {
            "You haven't been online at the same times yet.".into()
        };
    }
    let (mut daily, mut daily_labels, mut daily_avg, mut top_worlds, mut top_rows) = (Vec::new(), Vec::new(), String::new(), Vec::new(), 0);
    if is_me && tab == ACTIVITY {
        let days = match period {
            0 => 7,
            1 => 30,
            2 => 90,
            _ => 90,
        };
        let d = h.and_then(|h| h.daily_playtime(days).ok()).unwrap_or_default();
        let total: f32 = d.iter().map(|x| x.1).sum();
        daily_avg = format!("Daily average: {:.1} h", total / d.len().max(1) as f32);
        let step = (d.len() / 6).max(1);
        daily_labels = d.iter().enumerate().map(|(i, (day, _))| if i % step == 0 { format!("{}/{}", day.month(), day.day()).into() } else { SharedString::new() }).collect();
        daily = d.into_iter().map(|x| x.1).collect();
        let worlds = h.and_then(|h| h.most_visited_worlds(since, 10).ok()).unwrap_or_default();
        top_rows = worlds.len().div_ceil(3) as i32;
        top_worlds = worlds
            .iter()
            .enumerate()
            .map(|(i, (id, name, visits, minutes))| {
                let thumb = st.world_briefs.get(id).map(|b| b.thumbnail_image_url.clone()).unwrap_or_default();
                let pic = picture(st, &thumb, THUMB_PX, wanted);
                Tile {
                    title: format!("#{} {}", i + 1, if name.is_empty() { id.as_str() } else { name.as_str() }).into(),
                    detail: format!("{visits} visit{} · {}", if *visits == 1 { "" } else { "s" }, duration_words(*minutes)).into(),
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    col: (i % 3) as i32,
                    row: (i / 3) as i32,
                    ..Default::default()
                }
            })
            .collect();
    }
    let peak = if heat.iter().any(|&v| v > 0) { "From the times VRC-LC was running.".to_string() } else { String::new() };
    let current = st.favorites.friends.iter().find(|f| f.favorite_id == u.id).and_then(|f| f.tags.first()).map(String::as_str);
    let (fav_groups, fav_index) = fav_choices(st, FavoriteKind::Friend, current, &u.id);
    let links: Vec<SharedString> = u.bio_links.iter().filter(|l| !l.trim().is_empty()).map(|l| l.trim().into()).collect();
    let my_note = st.history.as_ref().and_then(|h| h.note(&u.id).ok().flatten()).unwrap_or_default();
    let json = if tab == JSON { json_rows(st.json.get(&u.id)) } else { Vec::new() };
    ProfileView {
        open: true,
        name: u.display_name.clone().into(),
        status: status.into(),
        status_label: status_label.into(),
        status_note: u.status_description.clone().into(),
        trust: u.trust_rank().into(),
        bio: u.bio.clone().into(),
        my_note: my_note.into(),
        is_friend: p.is_friend,
        can_join: joinable_location(p).is_some(),
        can_invite: p.is_friend && st.my_location.borrow().is_some(),
        can_request: p.is_friend && in_game,
        heat: ModelRc::new(VecModel::from(heat)),
        peak: peak.into(),
        pronouns: u.pronouns.clone().into(),
socials: ModelRc::new(VecModel::from(links.iter().map(|l| social_link(l)).collect::<Vec<_>>())),
                links: ModelRc::new(VecModel::from(links)),
        fav_groups,
        fav_index,
        has_banner: banner.is_some(),
        banner: banner.unwrap_or_default(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        initial: initial(&u.display_name),
        chips: ModelRc::new(VecModel::from(chips)),
        language_list: ModelRc::new(VecModel::from(languages)),
        badges: ModelRc::new(VecModel::from(badges)),
        is_me,
        avatar_name: avatar_name.into(),
        avatar_detail: avatar_detail.into(),
        has_avatar_picture: avatar_picture.is_some(),
        avatar_picture: avatar_picture.unwrap_or_default(),
        has_group: group.is_some(),
        group_name: group.as_ref().map(|g| g.name.clone()).unwrap_or_default().into(),
        group_detail: group.as_ref().map(|g| format!("{}.{} · {} members", g.short_code, g.discriminator, thousands(g.member_count as u64))).unwrap_or_default().into(),
        group_owner: group.as_ref().is_some_and(|g| g.owner_id == u.id),
        has_group_icon: group_icon.is_some(),
        group_icon: group_icon.unwrap_or_default(),
        has_group_banner: group_banner.is_some(),
        group_banner: group_banner.unwrap_or_default(),
        inst_has: parsed.is_some(),
        inst_world: if inst_world.is_empty() { "Loading…".into() } else { inst_world.into() },
        inst_has_picture: inst_picture.is_some(),
        inst_picture: inst_picture.unwrap_or_default(),
        inst_access: inst_access.into(),
        inst_group: inst_group.into(),
        inst_players: inst_players.into(),
        inst_people: ModelRc::new(VecModel::from(inst_people)),
        inst_rows,
        vrchat_note: u.note.clone().into(),
        stats: ModelRc::new(VecModel::from(stats)),
        info: ModelRc::new(VecModel::from(info)),
        own: ModelRc::new(VecModel::from(own)),
        tab_tiles: ModelRc::new(VecModel::from(tab_tiles)),
        tab_rows,
        tab_message: tab_message.into(),
        tab_total: tab_total.into(),
        json: ModelRc::new(VecModel::from(json)),
        period_index: period,
        active_text: active_text.into(),
        has_overlap,
        overlap: ModelRc::new(VecModel::from(overlap)),
        overlap_text: overlap_text.into(),
        overlap_pct,
        daily: ModelRc::new(VecModel::from(daily)),
        daily_labels: ModelRc::new(VecModel::from(daily_labels)),
        daily_avg: daily_avg.into(),
        top_worlds: ModelRc::new(VecModel::from(top_worlds)),
        top_rows,
        ..own_fields(st, is_me)
    }
}

/// Your own profile's editable values (UI-OWN-01).
pub(super) fn own_fields(st: &UiState, is_me: bool) -> ProfileView {
    let Some(me) = st.me.as_ref().filter(|_| is_me) else { return ProfileView::default() };
    // Bio, links and languages live on the profile page now, not the user record.
    let page = st.public_profiles.get(&me.id);
    let bio_links = page.map(|p| p.bio_links.clone()).unwrap_or_else(|| me.bio_links.clone());
    let link = |i: usize| SharedString::from(bio_links.get(i).cloned().unwrap_or_default());
    let langs: Vec<String> = page.map(|p| p.language_codes()).unwrap_or_else(|| me.tags.iter().filter_map(|t| t.strip_prefix("language_").map(str::to_string)).collect());
    let home = Location::parse(&me.home_location)
        .map(|l| l.world_id)
        .or_else(|| me.home_location.starts_with("wrld_").then(|| me.home_location.clone()))
        .map(|id| st.world_briefs.get(&id).map(|w| w.name.clone()).unwrap_or(id))
        .unwrap_or_default();
    let mut rep_choices: Vec<SharedString> = vec!["None".into()];
    let representable = super::representable(st);
    rep_choices.extend(representable.iter().map(|g| SharedString::from(g.name.as_str())));
    let rep_index = representable.iter().position(|g| g.is_representing).map(|i| i as i32 + 1).unwrap_or(0);
    ProfileView {
        rep_choices: ModelRc::new(VecModel::from(rep_choices)),
        rep_index,
        own_cloning: me.allow_avatar_copying,
        own_booping: me.is_booping_enabled,
        own_mutuals: !me.has_shared_connections_opt_out,
        own_discord: !me.has_discord_friends_opt_out,
        edit_pronouns: page.map(|p| p.pronouns.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| me.pronouns.clone()).into(),
        edit_bio: page.map(|p| p.bio.clone()).unwrap_or_else(|| me.bio.clone()).into(),
        edit_link1: link(0),
        edit_link2: link(1),
        edit_link3: link(2),
        edit_languages: langs.join(" ").into(),
        home_world: home.into(),
        ..Default::default()
    }
}

/// Sorts a bio link by site, for its icon and tooltip (UI-DET-PERSON-01).
pub(crate) fn social_link(url: &str) -> SocialLink {
    let (site, name) = link_site(url);
    let bare = url.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/');
    SocialLink { url: url.into(), site: site.into(), tip: format!("{name} · {bare}").into() }
}

/// The icon key and site name for a link, from its host. Unknown sites are "web".
pub(super) fn link_site(url: &str) -> (&'static str, &'static str) {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let host = host.rsplit_once('@').map_or(host.as_str(), |(_, h)| h).split(':').next().unwrap_or("").to_string();
    let is = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    const SITES: &[(&[&str], &str, &str)] = &[
        (&["x.com", "twitter.com", "fxtwitter.com", "vxtwitter.com"], "x", "X (Twitter)"),
        (&["youtube.com", "youtu.be"], "youtube", "YouTube"),
        (&["twitch.tv"], "twitch", "Twitch"),
        (&["discord.gg", "discord.com", "discordapp.com"], "discord", "Discord"),
        (&["instagram.com"], "instagram", "Instagram"),
        (&["tiktok.com"], "tiktok", "TikTok"),
        (&["bsky.app"], "bluesky", "Bluesky"),
        (&["github.com"], "github", "GitHub"),
        (&["patreon.com"], "patreon", "Patreon"),
        (&["ko-fi.com"], "kofi", "Ko-fi"),
        (&["kick.com"], "kick", "Kick"),
        (&["reddit.com"], "reddit", "Reddit"),
        (&["steamcommunity.com", "steampowered.com"], "steam", "Steam"),
        (&["facebook.com", "fb.com"], "facebook", "Facebook"),
        (&["spotify.com", "soundcloud.com", "bandcamp.com"], "music", "Music"),
        (&["booth.pm", "gumroad.com", "jinxxy.com", "payhip.com", "itch.io", "etsy.com"], "shop", "Shop"),
        (&["linktr.ee", "carrd.co", "beacons.ai", "lnk.bio", "solo.to", "allmylinks.com"], "links", "Links"),
    ];
    SITES.iter().find(|(domains, _, _)| domains.iter().any(|d| is(d))).map_or(("web", "Website"), |(_, key, name)| (*key, *name))
}
