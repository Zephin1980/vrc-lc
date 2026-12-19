//! An avatar's page.

use super::*;

pub(super) fn avatar_view(st: &UiState, wanted: &mut Vec<Want>) -> AvatarView {
    let Some(a) = &st.avatar else { return AvatarView::default() };
    let url = if a.image_url.is_empty() { a.thumbnail_image_url.clone() } else { a.image_url.clone() };
    let mut pic = picture(st, &url, PICTURE_PX, wanted);
    if pic.is_none() {
        pic = st.pictures.get(&picture_key(&a.thumbnail_image_url, THUMB_PX)).cloned();
    }
    let platforms: Vec<String> = ["standalonewindows", "android", "ios"]
        .iter()
        .filter_map(|p| {
            let pkg = a.unity_packages.iter().find(|u| u.platform == *p && !u.performance_rating.is_empty()).or_else(|| a.unity_packages.iter().find(|u| u.platform == *p))?;
            let word = match *p {
                "standalonewindows" => "PC",
                "android" => "Android",
                _ => "iOS",
            };
            Some(if pkg.performance_rating.is_empty() || pkg.performance_rating == "None" {
                word.to_string()
            } else {
                format!("{word} ({})", crate::account_ui::performance_words(&pkg.performance_rating))
            })
        })
        .collect();
    let info = vec![
        pair("Release", match a.release_status.as_str() {
            "public" => "Public",
            "private" => "Private",
            _ => "",
        }),
        pair("Version", if a.version > 0 { a.version.to_string() } else { String::new() }),
        pair("Uploaded", short_date(&a.created_at).unwrap_or_default()),
        pair("Updated", short_date(&a.updated_at).map(|_| format!("{} ago", iso_ago(&a.updated_at))).unwrap_or_default()),
    ];
    let current = st.favorites.avatars.iter().find(|f| f.id == a.id).map(|f| f.favorite_group.as_str());
    let (fav_groups, fav_index) = fav_choices(&st.favorites, FavoriteKind::Avatar, current);
    let tab = with_d(|d| d.tab);
    AvatarView {
        name: (if a.name.is_empty() { "Avatar" } else { &a.name }).into(),
        author: a.author_name.clone().into(),
        description: a.description.clone().into(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        facts: SharedString::new(),
        platforms: platforms.join(", ").into(),
        tags: vrclc_core::api::author_tags(&a.tags).join(", ").into(),
        fav_groups,
        fav_index,
        info: ModelRc::new(VecModel::from(info)),
        json: ModelRc::new(VecModel::from(if tab == JSON { json_rows(st.json.get(&a.id)) } else { Vec::new() })),
    }
}
