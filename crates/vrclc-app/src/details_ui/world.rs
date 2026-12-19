//! A world's page.

use super::*;

pub(super) fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / 1_048_576.0)
}

pub(super) fn world_view(st: &mut UiState, wanted: &mut Vec<Want>) -> WorldView {
    let Some(w) = st.world.clone() else { return WorldView::default() };
    let signed_in = st.me.is_some();
    let url = if w.image_url.is_empty() { w.thumbnail_image_url.clone() } else { w.image_url.clone() };
    let mut pic = picture(st, &url, PICTURE_PX, wanted);
    if pic.is_none() {
        pic = st.pictures.get(&picture_key(&w.thumbnail_image_url, THUMB_PX)).cloned();
    }
    let sizes: Vec<Chip> = st
        .world_sizes
        .get(&w.id)
        .map(|v| v.iter().map(|(p, b)| chip(megabytes(*b), if p == "PC" { rgb(0x60a5fa) } else { rgb(0x4ade80) }, if p == "PC" { 1 } else { 2 })).collect())
        .unwrap_or_default();
    let capacity = if w.recommended_capacity > 0 && w.recommended_capacity != w.capacity {
        format!("{} ({})", w.recommended_capacity, w.capacity)
    } else {
        w.capacity.to_string()
    };
    let mut info = vec![
        pair("Created", short_date(&w.created_at).map(|_| iso_ago(&w.created_at)).unwrap_or_default()),
        pair("Last updated", short_date(&w.updated_at).map(|_| format!("{} ago", iso_ago(&w.updated_at))).unwrap_or_default()),
        pair("Capacity", capacity),
        pair("Visits", if w.visits > 0 { thousands(w.visits) } else { String::new() }),
        pair("Favorites", if w.favorites > 0 { thousands(w.favorites) } else { String::new() }),
        pair("Popularity · heat", if w.popularity > 0 || w.heat > 0 { format!("{} · {}", w.popularity, w.heat) } else { String::new() }),
    ];
    if let Some(d) = short_date(&w.publication_date) {
        info.push(pair("Published", d));
    }
    let platforms = vrclc_core::api::platform_list(&w.unity_packages);
    if !platforms.is_empty() {
        info.push(pair("Platforms", platforms));
    }
    let (visits, last, minutes) = st.history.as_ref().and_then(|h| h.world_stats(&w.id).ok()).unwrap_or((0, None, 0));
    let local = vec![
        pair("Last visited", last.map(|t| format!("{} ago", ago(t))).unwrap_or_default()),
        pair("Visit count", if visits > 0 { visits.to_string() } else { String::new() }),
        pair("Time spent", if minutes > 0 { duration_words(minutes) } else { String::new() }),
    ];
    // Instances: the public ones VRChat lists, plus any your friends are in.
    let mut locations: Vec<(String, Option<u32>)> = w.instances.iter().map(|(id, n)| (format!("{}:{id}", w.id), Some(*n))).collect();
    for v in &st.friends {
        if let Presence::InGame { location } = &v.friend.presence {
            if location.starts_with(&format!("{}:", w.id)) && !locations.iter().any(|(l, _)| l == location) {
                locations.push((location.clone(), None));
            }
        }
    }
    let mut rows = Vec::new();
    for (loc, count) in &locations {
        let l = Location::parse(loc);
        let info = st.instance_infos.get(loc);
        let people = friends_at(st, loc);
        let (tiles, trows) = person_tiles(st, &people, wanted);
        let users = info.map(|i| i.user_count).or(*count);
        let cap = info.map(|i| i.capacity).filter(|c| *c > 0).unwrap_or(w.capacity);
        let group = l.as_ref().and_then(|l| instance_group(st, l, info, wanted)).map(|g| format!(" ({g})")).unwrap_or_default();
        rows.push(InstanceRow {
            region: l.as_ref().and_then(|l| l.region.clone()).unwrap_or_else(|| "us".into()).to_uppercase().into(),
            title: l.as_ref().map(|l| format!("{} · #{}{group}", l.access, l.instance_name)).unwrap_or_else(|| loc.clone()).into(),
            detail: match users {
                Some(n) => format!("{n}/{cap}"),
                None => format!("{} friend{}", people.len(), if people.len() == 1 { "" } else { "s" }),
            }
            .into(),
            people: ModelRc::new(VecModel::from(tiles)),
            rows: trows,
            age_gate: info.is_some_and(|i| i.age_gate),
        });
        if count.is_none() && info.is_none() {
            wanted.push(Want::Command(Command::LoadInstanceInfo { location: loc.clone() }));
        }
    }
    st.world_locations = locations.into_iter().map(|(l, _)| l).collect();
    let badge = if w.tags.iter().any(|t| t == "system_labs") { "Community Labs" } else { "" };
    let current = st.favorites.worlds.iter().find(|f| f.id == w.id).map(|f| f.favorite_group.as_str());
    let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::World, current);
    let memo = st.history.as_ref().and_then(|h| h.note(&w.id).ok().flatten()).unwrap_or_default();
    let tab = with_d(|d| d.tab);
    WorldView {
        open: true,
        name: w.name.clone().into(),
        author: w.author_name.clone().into(),
        stats: SharedString::new(),
        description: w.description.clone().into(),
        instances: ModelRc::default(),
        signed_in,
        is_favorite: current.is_some(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        facts: SharedString::new(),
        badge: badge.into(),
        tags: vrclc_core::api::author_tags(&w.tags).join(", ").into(),
        fav_groups,
        fav_index,
        release: match w.release_status.as_str() {
            "public" => "Public",
            "private" => "Private",
            _ => "",
        }
        .into(),
        sizes: ModelRc::new(VecModel::from(sizes)),
        info: ModelRc::new(VecModel::from(info)),
        local: ModelRc::new(VecModel::from(local)),
        memo: memo.into(),
        public_count: w.public_occupants as i32,
        private_count: w.private_occupants as i32,
        rich_instances: ModelRc::new(VecModel::from(rows)),
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(st.json.get(&w.id)) } else { Vec::new() })),
    }
}
