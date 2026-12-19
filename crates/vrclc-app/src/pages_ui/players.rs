//! Player List: who is in your instance now (or was, in the last one).

use super::*;

// ------------------------------------------------------------------ Player List

pub(super) fn players(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let mut wanted = Vec::new();
    let mut commands = Vec::new();
    let data = with_state(|st| {
        if !vrclc_core::process::vrchat_running() {
            return None;
        }
        let h = st.history.as_ref()?;
        let inst = h.recent_instances(1).ok()?.into_iter().next()?;
        let players = h.players(inst.id, true).unwrap_or_default();
        let world = st.world_briefs.get(&inst.location.world_id).cloned();
        if world.is_none() {
            commands.push(Command::LoadWorld { world_id: inst.location.world_id.clone() });
        }
        let missing: Vec<String> = players
            .iter()
            .filter(|p| p.user_id.starts_with("usr_") && person_info(st, &p.user_id).is_none() && !st.user_cache_requested.contains(&p.user_id))
            .map(|p| p.user_id.clone())
            .collect();
        for id in &missing {
            st.user_cache_requested.insert(id.clone());
        }
        if !missing.is_empty() {
            commands.push(Command::LoadUserBriefs { user_ids: missing });
        }
        let now = Local::now().naive_local();
        let friend_count = players.iter().filter(|p| st.friends.iter().any(|v| v.friend.user.id == p.user_id)).count();
        let rows: Vec<Row> = players
            .iter()
            .map(|p| {
                let info = person_info(st, &p.user_id);
                let is_friend = st.friends.iter().any(|v| v.friend.user.id == p.user_id);
                let icon = info.and_then(|u| picture(st, u.icon_url(), ICON_PX, &mut wanted));
                let mins = (now - p.joined_at).num_minutes().max(0);
                let rank = info.map(|u| u.trust_rank()).unwrap_or("");
                let mut icons = Vec::new();
                if is_friend {
                    icons.push("♥");
                }
                if info.is_some_and(|u| u.age_verification_status == "18+") {
                    icons.push("18+");
                }
                let platform = info.map(|u| match u.last_platform.as_str() {
                    "standalonewindows" => "PC",
                    "android" => "Android",
                    "ios" => "iOS",
                    _ => "",
                }).unwrap_or("");
                let langs = info.map(|u| u.languages().join(" ").to_uppercase()).unwrap_or_default();
                let note = h.note(&p.user_id).ok().flatten().unwrap_or_default();
                Row {
                    keys: vec![n(0), n(mins), t(&p.name), t(rank), t(""), t(""), t(platform), t(&langs), n(0), t(&note)],
                    cells: vec![
                        pic(icon),
                        text(duration_words(mins)),
                        name(p.name.clone()),
                        colored(rank, rank_color(rank)),
                        status_cell(info.map(|u| u.status.as_str()).unwrap_or(""), info.map(|u| u.status_description.clone()).unwrap_or_default()),
                        text(icons.join(" ")),
                        text(platform),
                        dim(langs),
                        text(info.map(|u| u.bio_links.len()).filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default()),
                        dim(note),
                    ],
                    dim: false,
                    expand: None,
                    payload: Payload::Person { id: p.user_id.clone(), name: p.name.clone() },
                }
            })
            .collect();
        let w = world.unwrap_or_default();
        let pic_ = picture(st, &w.thumbnail_image_url, THUMB_PX, &mut wanted);
        let mut chips = Vec::new();
        if !w.release_status.is_empty() {
            chips.push(crate::Chip { text: (if w.release_status == "public" { "Public" } else { "Private" }).into(), color: Color::from_argb_u8(0, 0, 0, 0), icon: 0 });
        }
        if let Some(sizes) = st.world_sizes.get(&w.id) {
            for (p, b) in sizes {
                chips.push(crate::Chip { text: format!("{:.2} MB", *b as f64 / 1_048_576.0).into(), color: if p == "PC" { rgb(0x60a5fa) } else { rgb(0x4ade80) }, icon: if p == "PC" { 1 } else { 2 } });
            }
        }
        let since = duration_words((now - inst.joined_at).num_minutes().max(0));
        let region = inst.location.region.clone().unwrap_or_default().to_uppercase();
        let info = vec![
            crate::InfoPair { label: "Capacity".into(), value: (if w.recommended_capacity > 0 { format!("{} ({})", w.recommended_capacity, w.capacity) } else { w.capacity.to_string() }).into() },
            crate::InfoPair { label: "Last updated".into(), value: fmt_full(iso(&w.updated_at)).into() },
            crate::InfoPair { label: "Created".into(), value: fmt_full(iso(&w.created_at)).into() },
        ];
        Some((
            inst.world_name.clone().unwrap_or(w.name.clone()),
            w.author_name.clone(),
            pic_,
            chips,
            format!("{region} · {} · #{}", inst.location.access, inst.location.instance_name),
            format!("{} ({friend_count}) — {since}", players.len()),
            w.description.clone(),
            info,
            rows,
            inst.location.world_id.clone(),
        ))
    })
    .flatten();
    for c in commands {
        send(c);
    }
    match data {
        None => g.set_players_has(false),
        Some((world, author, pic_, chips, instance, count, description, info, rows, world_id)) => {
            g.set_players_has(true);
            g.set_players_world(world.as_str().into());
            g.set_players_author(author.into());
            g.set_players_has_picture(pic_.is_some());
            g.set_players_picture(pic_.unwrap_or_default());
            g.set_players_chips(ModelRc::new(VecModel::from(chips)));
            g.set_players_instance(instance.into());
            g.set_players_count(count.into());
            g.set_players_description(description.into());
            g.set_players_info(ModelRc::new(VecModel::from(info)));
            WORLD_HERE.with(|w| *w.borrow_mut() = (world_id, world));
            show_table(
                ui,
                "players",
                &[
                    col("Avatar", 40.0, false),
                    col("Timer", 80.0, true),
                    col("Display Name", 180.0, true),
                    col("Rank", 110.0, true),
                    stretch("Status", 180.0, false),
                    col("Icons", 60.0, false),
                    col("Platform", 70.0, true),
                    col("Language", 100.0, true),
                    col("Bio links", 70.0, false),
                    col("Note", 140.0, true),
                ],
                rows,
                1,
            );
        }
    }
    finish(wanted);
}

thread_local! {
    /// The world shown on the Player List (for clicking its header).
    pub(super) static WORLD_HERE: RefCell<(String, String)> = RefCell::new(Default::default());
}
