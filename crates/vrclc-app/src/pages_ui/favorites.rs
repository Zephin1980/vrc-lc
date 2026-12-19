//! Favorite Friends, Worlds and Avatars, VRChat's groups and local ones.

use super::*;

// ------------------------------------------------------------------ Favorites

pub(super) fn fav_kind(ui: &MainWindow) -> (FavoriteKind, &'static str) {
    match ui.global::<Pages>().get_fav_kind() {
        0 => (FavoriteKind::Friend, "friend"),
        1 => (FavoriteKind::World, "world"),
        _ => (FavoriteKind::Avatar, "avatar"),
    }
}

pub(super) fn favorites(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let (kind, kind_s) = fav_kind(ui);
    let q = query("favorites");
    let sort = g.get_fav_sort();
    let edit = g.get_fav_edit();
    let (sel_local, sel_index) = with_p(|p| p.fav_group);
    let selected = with_p(|p| p.fav_selected.clone());
    let mut wanted = Vec::new();
    let out = with_state(|st| {
        let limit = match kind {
            FavoriteKind::Friend => st.favorites.limits.friend,
            FavoriteKind::World => st.favorites.limits.world,
            FavoriteKind::Avatar => st.favorites.limits.avatar,
        };
        let groups = fav_groups(&st.favorites, kind);
        let count = |name: &str| match kind {
            FavoriteKind::Friend => st.favorites.friends.iter().filter(|f| f.tags.iter().any(|t| t == name)).count(),
            FavoriteKind::World => st.favorites.worlds.iter().filter(|w| w.favorite_group == name).count(),
            FavoriteKind::Avatar => st.favorites.avatars.iter().filter(|a| a.favorite_group == name).count(),
        };
        let vis = |v: &str| match v {
            "public" => "Public",
            "friends" => "Friends",
            _ => "Private",
        };
        let cards: Vec<GroupCard> = groups
            .iter()
            .enumerate()
            .map(|(i, gr)| GroupCard {
                name: fav_group_title(gr).into(),
                count: format!("{}/{limit}", count(&gr.name)).into(),
                visibility: vis(&gr.visibility).into(),
                selected: !sel_local && i == sel_index,
                local: false,
            })
            .collect();
        let mut locals = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
        let worn = if kind == FavoriteKind::Avatar { st.history.as_ref().and_then(|h| h.worn_avatars().ok()).unwrap_or_default() } else { Vec::new() };
        if kind == FavoriteKind::Avatar {
            locals.insert(0, vrclc_core::local_data::LocalGroup { id: -1, kind: "avatar".into(), name: "Local History".into(), count: worn.len() });
        }
        let local_cards: Vec<GroupCard> = locals
            .iter()
            .enumerate()
            .map(|(i, l)| GroupCard {
                name: l.name.as_str().into(),
                count: if l.id == -1 { format!("{}/{}", l.count, vrclc_core::local_data::AVATAR_HISTORY).into() } else { l.count.to_string().into() },
                visibility: (if l.id == -1 { "Avatars you've worn" } else { "On this computer" }).into(),
                selected: sel_local && i == sel_index,
                local: true,
            })
            .collect();
        // The selected group's items: (thing id, title, detail, picture, round, status, time, payload, locked)
        let mut items: Vec<(String, String, String, String, bool, String, Option<NaiveDateTime>, Payload, bool)> = Vec::new();
        let mut title = String::new();
        let (mut group_local, mut visibility) = (false, 0);
        if !sel_local {
            if let Some(gr) = groups.get(sel_index) {
                title = format!("{} {}/{limit}", fav_group_title(gr), count(&gr.name));
                visibility = match gr.visibility.as_str() {
                    "public" => 0,
                    "friends" => 1,
                    _ => 2,
                };
                match kind {
                    FavoriteKind::Friend => {
                        for f in st.favorites.friends.iter().filter(|f| f.tags.contains(&gr.name)) {
                            let v = st.friends.iter().find(|v| v.friend.user.id == f.favorite_id);
                            let (nm, detail, url, status) = match v {
                                Some(v) => (v.friend.user.display_name.clone(), v.friend.user.status_description.clone(), v.friend.user.icon_url().to_string(), if v.friend.presence == Presence::Offline { "offline".to_string() } else { v.friend.user.status.clone() }),
                                None => (f.favorite_id.clone(), "Not on your friends list".into(), String::new(), String::new()),
                            };
                            items.push((f.favorite_id.clone(), nm.clone(), detail, url, true, status, None, Payload::Person { id: f.favorite_id.clone(), name: nm }, false));
                        }
                    }
                    FavoriteKind::World => {
                        for w in st.favorites.worlds.iter().filter(|w| w.favorite_group == gr.name) {
                            items.push((w.id.clone(), w.name.clone(), format!("{} ({})", w.author_name, w.occupants), w.thumbnail_image_url.clone(), false, String::new(), None, Payload::World { id: w.id.clone(), name: w.name.clone() }, false));
                        }
                    }
                    FavoriteKind::Avatar => {
                        for a in st.favorites.avatars.iter().filter(|a| a.favorite_group == gr.name) {
                            items.push((a.id.clone(), a.name.clone(), a.author_name.clone(), a.thumbnail_image_url.clone(), false, String::new(), None, Payload::Avatar { id: a.id.clone(), name: a.name.clone() }, a.release_status == "private"));
                        }
                    }
                }
            }
        } else if let Some(l) = locals.get(sel_index) {
            group_local = true;
            title = format!("{} {}", l.name, l.count);
            if l.id == -1 {
                for a in &worn {
                    items.push((a.avatar_id.clone(), a.name.clone(), a.author.clone(), a.picture.clone(), false, String::new(), a.worn_at, Payload::Avatar { id: a.avatar_id.clone(), name: a.name.clone() }, false));
                }
            } else {
                for f in st.history.as_ref().and_then(|h| h.local_favorites(l.id).ok()).unwrap_or_default() {
                    let payload = match kind {
                        FavoriteKind::Friend => Payload::Person { id: f.thing_id.clone(), name: f.name.clone() },
                        FavoriteKind::World => Payload::World { id: f.thing_id.clone(), name: f.name.clone() },
                        FavoriteKind::Avatar => Payload::Avatar { id: f.thing_id.clone(), name: f.name.clone() },
                    };
                    let status = if kind == FavoriteKind::Friend { st.friends.iter().find(|v| v.friend.user.id == f.thing_id).map(|v| v.friend.user.status.clone()).unwrap_or_default() } else { String::new() };
                    items.push((f.thing_id.clone(), f.name.clone(), f.detail.clone(), f.picture.clone(), kind == FavoriteKind::Friend, status, f.added, payload, false));
                }
            }
        }
        items.retain(|i| matches(&q, &[&i.1, &i.2]));
        match sort {
            0 => items.sort_by_key(|i| i.1.to_lowercase()),
            1 => items.sort_by(|a, b| b.6.cmp(&a.6)),
            _ => items.sort_by_key(|i| (i.5 == "offline" || i.5.is_empty(), i.1.to_lowercase())),
        }
        let cards_out: Vec<PictureCard> = items
            .iter()
            .map(|i| {
                let img = picture(st, &i.3, if i.4 { ICON_PX } else { THUMB_PX }, &mut wanted);
                PictureCard {
                    title: i.1.as_str().into(),
                    detail: i.2.as_str().into(),
                    has_picture: img.is_some(),
                    picture: img.unwrap_or_default(),
                    round: i.4,
                    status: i.5.as_str().into(),
                    initial: initial(&i.1),
                    selected: edit && selected.contains(&i.0),
                    locked: i.8,
                    ..Default::default()
                }
            })
            .collect();
        let payloads: Vec<(String, Payload)> = items.into_iter().map(|i| (i.0, i.7)).collect();
        let mut targets: Vec<SharedString> = groups.iter().map(|gr| SharedString::from(fav_group_title(gr))).collect();
        targets.extend(locals.iter().filter(|l| l.id != -1).map(|l| SharedString::from(format!("Local: {}", l.name))));
        (cards, local_cards, title, cards_out, payloads, targets, group_local, visibility)
    });
    let Some((cards, local_cards, title, cards_out, payloads, targets, group_local, visibility)) = out else { return };
    with_p(|p| p.fav_payloads = payloads);
    g.set_fav_groups(ModelRc::new(VecModel::from(cards)));
    g.set_fav_local_groups(ModelRc::new(VecModel::from(local_cards)));
    g.set_fav_title(title.into());
    g.set_fav_cards(ModelRc::new(VecModel::from(cards_out)));
    g.set_fav_move_targets(ModelRc::new(VecModel::from(targets)));
    g.set_fav_group_local(group_local);
    g.set_fav_group_visibility(visibility);
    g.set_fav_selected_count(with_p(|p| p.fav_selected.len()) as i32);
    finish(wanted);
}

pub(super) fn connect_favorites(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let weak = ui.as_weak();
    g.on_fav_group_clicked(move |local, i| {
        with_p(|p| {
            p.fav_group = (local, i.max(0) as usize);
            p.fav_selected.clear();
        });
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_card_clicked(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let item = with_p(|p| p.fav_payloads.get(i.max(0) as usize).cloned());
        let Some((thing, payload)) = item else { return };
        if ui.global::<Pages>().get_fav_edit() {
            with_p(|p| {
                if !p.fav_selected.remove(&thing) {
                    p.fav_selected.insert(thing);
                }
            });
            refresh(&ui);
        } else {
            open_payload(&ui, payload);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_edit_changed(move |_| {
        with_p(|p| p.fav_selected.clear());
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    let weak = ui.as_weak();
    g.on_fav_sort_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui);
        }
    });
    g.on_fav_refresh(|| send(Command::LoadFavorites));
    let weak = ui.as_weak();
    g.on_fav_new_group(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let (_, kind_s) = fav_kind(&ui);
        with_state(|st| {
            if let Some(h) = st.history.as_mut() {
                let _ = h.add_local_group(kind_s, &name, Local::now().naive_local());
            }
        });
        refresh(&ui);
    });
    let weak = ui.as_weak();
    g.on_fav_rename_group(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let (kind, kind_s) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        if local {
            with_state(|st| {
                let groups = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
                let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
                if let Some(gr) = groups.get(i.wrapping_sub(offset)).filter(|_| i >= offset) {
                    if let Some(h) = st.history.as_mut() {
                        let _ = h.rename_local_group(gr.id, &name);
                    }
                }
            });
            refresh(&ui);
        } else if let Some(gname) = with_state(|st| fav_groups(&st.favorites, kind).get(i).map(|g| g.name.clone())).flatten() {
            send(Command::UpdateFavoriteGroup { kind, name: gname, display_name: Some(name), visibility: None });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_visibility(move |v| {
        let Some(ui) = weak.upgrade() else { return };
        let (kind, _) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        if local {
            return;
        }
        let vis = ["public", "friends", "private"][v.clamp(0, 2) as usize].to_string();
        if let Some(gname) = with_state(|st| fav_groups(&st.favorites, kind).get(i).map(|g| g.name.clone())).flatten() {
            send(Command::UpdateFavoriteGroup { kind, name: gname, display_name: None, visibility: Some(vis) });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_delete_group(move || {
        let Some(ui) = weak.upgrade() else { return };
        let (kind, kind_s) = fav_kind(&ui);
        let (local, i) = with_p(|p| p.fav_group);
        let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
        if !local || i < offset {
            return;
        }
        let target = with_state(|st| st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).and_then(|g| g.get(i - offset).cloned())).flatten();
        if let Some(gr) = target {
            ask(&ui, &format!("Delete \"{}\"?", gr.name), &format!("The local group and its {} entries will be removed from VRC-LC. Nothing changes on VRChat.", gr.count), "Delete", move |ui| {
                with_state(|st| {
                    if let Some(h) = st.history.as_mut() {
                        let _ = h.delete_local_group(gr.id);
                    }
                });
                with_p(|p| p.fav_group = (false, 0));
                refresh(ui);
            });
        }
    });
    let weak = ui.as_weak();
    g.on_fav_move(move |target| {
        let Some(ui) = weak.upgrade() else { return };
        move_selected(&ui, target.max(0) as usize);
    });
    let weak = ui.as_weak();
    g.on_fav_remove_selected(move || {
        let Some(ui) = weak.upgrade() else { return };
        let count = with_p(|p| p.fav_selected.len());
        ask(&ui, &format!("Remove {count} from this group?"), "They'll be taken out of this favorite group.", "Remove", |ui| remove_selected(ui));
    });
}

/// Moves the edit-mode selection to VRChat group `target`, or a local group after them.
pub(super) fn move_selected(ui: &MainWindow, target: usize) {
    let (kind, kind_s) = fav_kind(ui);
    let (from_local, from_i) = with_p(|p| p.fav_group);
    let selected: Vec<String> = with_p(|p| p.fav_selected.iter().cloned().collect());
    let infos: Vec<(String, String, String, String)> = with_p(|p| {
        p.fav_payloads
            .iter()
            .filter(|(id, _)| selected.contains(id))
            .map(|(id, pl)| {
                let name = match pl {
                    Payload::Person { name, .. } | Payload::World { name, .. } | Payload::Avatar { name, .. } => name.clone(),
                    _ => id.clone(),
                };
                (id.clone(), name, String::new(), String::new())
            })
            .collect()
    });
    with_state(|st| {
        let vr_groups: Vec<String> = fav_groups(&st.favorites, kind).iter().map(|g| g.name.clone()).collect();
        let locals = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
        let picture_of = |id: &str| -> (String, String) {
            match kind {
                FavoriteKind::World => st.favorites.worlds.iter().find(|w| w.id == id).map(|w| (format!("by {}", w.author_name), w.thumbnail_image_url.clone())).unwrap_or_default(),
                FavoriteKind::Avatar => st.favorites.avatars.iter().find(|a| a.id == id).map(|a| (a.author_name.clone(), a.thumbnail_image_url.clone())).unwrap_or_default(),
                FavoriteKind::Friend => st.friends.iter().find(|v| v.friend.user.id == id).map(|v| (v.friend.user.status_description.clone(), v.friend.user.icon_url().to_string())).unwrap_or_default(),
            }
        };
        if target < vr_groups.len() {
            for (id, ..) in &infos {
                send(Command::SetFavoriteGroup { kind, thing_id: id.clone(), group: Some(vr_groups[target].clone()) });
            }
        } else if let Some(gr) = locals.get(target - vr_groups.len()) {
            let now = Local::now().naive_local();
            for (id, name, ..) in &infos {
                let (detail, picture) = picture_of(id);
                if let Some(h) = st.history.as_mut() {
                    let _ = h.add_local_favorite(&LocalFavorite { group_id: gr.id, thing_id: id.clone(), name: name.clone(), detail, picture, added: None }, now);
                }
            }
            // Moving out of a local group removes it there.
            if from_local {
                let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
                if from_i >= offset {
                    if let Some(src) = locals.get(from_i - offset) {
                        if src.id != gr.id {
                            for (id, ..) in &infos {
                                if let Some(h) = st.history.as_mut() {
                                    let _ = h.remove_local_favorite(src.id, id);
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    with_p(|p| p.fav_selected.clear());
    refresh_soon(ui);
}

pub(super) fn remove_selected(ui: &MainWindow) {
    let (kind, kind_s) = fav_kind(ui);
    let (local, i) = with_p(|p| p.fav_group);
    let selected: Vec<String> = with_p(|p| p.fav_selected.drain().collect());
    if local {
        let offset = if kind == FavoriteKind::Avatar { 1 } else { 0 };
        if i >= offset {
            with_state(|st| {
                let groups = st.history.as_ref().and_then(|h| h.local_groups(kind_s).ok()).unwrap_or_default();
                if let Some(gr) = groups.get(i - offset) {
                    for id in &selected {
                        if let Some(h) = st.history.as_mut() {
                            let _ = h.remove_local_favorite(gr.id, id);
                        }
                    }
                }
            });
        }
    } else {
        for id in selected {
            send(Command::SetFavoriteGroup { kind, thing_id: id, group: None });
        }
    }
    refresh_soon(ui);
}
