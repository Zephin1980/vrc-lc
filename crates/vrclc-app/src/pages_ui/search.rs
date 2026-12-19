//! Search: people, worlds and groups.

use super::*;

// ------------------------------------------------------------------ Search

pub(super) fn search(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let tab = g.get_search_tab();
    let by_login = g.get_search_by_login();
    let mut wanted = Vec::new();
    let (tiles, payloads, message) = with_state(|st| {
        let mut items: Vec<(String, String, String, bool, String, Payload)> = match tab {
            0 => {
                let mut people = st.people.clone();
                if by_login {
                    people.sort_by(|a, b| b.last_login.cmp(&a.last_login));
                }
                people
                    .into_iter()
                    .map(|u| {
                        let detail = if u.status_description.is_empty() { u.trust_rank().to_string() } else { format!("{} · {}", u.trust_rank(), u.status_description) };
                        (u.display_name.clone(), detail, u.icon_url().to_string(), true, u.status.clone(), Payload::Person { id: u.id, name: u.display_name })
                    })
                    .collect()
            }
            1 => st
                .worlds
                .iter()
                .map(|w| {
                    let labs = if w.is_labs() { " · Labs" } else { "" };
                    (w.name.clone(), format!("by {} · {} people{labs}", w.author_name, w.occupants), w.thumbnail_image_url.clone(), false, String::new(), Payload::World { id: w.id.clone(), name: w.name.clone() })
                })
                .collect(),
            _ => st
                .group_results
                .iter()
                .map(|gr| {
                    (gr.name.clone(), format!("{}.{} · {} members", gr.short_code, gr.discriminator, gr.member_count), gr.icon_url.clone(), true, String::new(), Payload::Group { id: gr.id.clone(), name: gr.name.clone() })
                })
                .collect(),
        };
        let tiles: Vec<Tile> = items
            .iter_mut()
            .enumerate()
            .map(|(i, (title, detail, url, round, status, _))| {
                let img = picture(st, url, if *round { ICON_PX } else { THUMB_PX }, &mut wanted);
                Tile {
                    title: title.as_str().into(),
                    detail: detail.as_str().into(),
                    has_picture: img.is_some(),
                    picture: img.unwrap_or_default(),
                    round: *round,
                    status: status.as_str().into(),
                    initial: initial(title),
                    col: (i % 3) as i32,
                    row: (i / 3) as i32,
                    ..Default::default()
                }
            })
            .collect();
        let payloads = items.into_iter().map(|x| x.5).collect::<Vec<_>>();
        (tiles, payloads, String::new())
    })
    .unwrap_or_default();
    let rows = tiles.len().div_ceil(3) as i32;
    with_p(|p| p.search_payloads = payloads);
    g.set_search_rows(rows);
    g.set_search_tiles(ModelRc::new(VecModel::from(tiles)));
    g.set_search_message(message.into());
    finish(wanted);
}
