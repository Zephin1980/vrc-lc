//! My Avatars.

use super::*;

// ------------------------------------------------------------------ My Avatars

pub(super) fn my_avatars(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    let filter = g.get_avatar_filter();
    let q = query("avatars");
    let mut wanted = Vec::new();
    let (cards, payloads) = with_state(|st| {
        let current = st.me.as_ref().map(|m| m.current_avatar.clone()).unwrap_or_default();
        let mut list: Vec<_> = st
            .my_avatars
            .iter()
            .filter(|a| match filter {
                1 => a.release_status == "public",
                2 => a.release_status != "public",
                _ => true,
            })
            .filter(|a| matches(&q, &[&a.name]))
            .collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut cards = Vec::new();
        let mut payloads = Vec::new();
        for a in list {
            let img = picture(st, &a.thumbnail_image_url, THUMB_PX, &mut wanted);
            cards.push(PictureCard {
                title: a.name.as_str().into(),
                detail: (if a.release_status == "public" { "Public" } else { "Private" }).into(),
                has_picture: img.is_some(),
                picture: img.unwrap_or_default(),
                pc: a.unity_packages.iter().any(|p| p.platform == "standalonewindows"),
                android: a.unity_packages.iter().any(|p| p.platform == "android"),
                current: a.id == current,
                locked: a.release_status != "public",
                initial: initial(&a.name),
                ..Default::default()
            });
            payloads.push(Payload::Avatar { id: a.id.clone(), name: a.name.clone() });
        }
        (cards, payloads)
    })
    .unwrap_or_default();
    with_p(|p| p.avatar_payloads = payloads);
    g.set_avatar_cards(ModelRc::new(VecModel::from(cards)));
    finish(wanted);
}
