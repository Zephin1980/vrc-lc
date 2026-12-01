//! How the Friends tab groups and orders friends, VRChat style:
//!
//! 1. your favorite friend groups, each its own section (friends in VRChat);
//! 2. friends in VRChat by status: Join Me, Online, Ask Me, Do Not Disturb;
//! 3. offline friends (hidden unless turned on);
//! 4. friends online somewhere other than VRChat (website, mobile app), at the bottom
//!    (can be hidden).
//!
//! Offline and other-platform friends always go in their own sections, favorites too.
//!
//! Every section can be collapsed; the choices live in settings.toml.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::friends::{Friend, Presence};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FriendsListSettings {
    /// A section per favorite friend group, before everyone else.
    pub favorite_groups: bool,
    /// Split friends in VRChat by status; otherwise one "In VRChat" section.
    pub by_status: bool,
    pub show_offline: bool,
    /// Friends on the website or mobile app.
    pub show_elsewhere: bool,
    /// Keys of collapsed sections.
    pub collapsed: Vec<String>,
}

impl Default for FriendsListSettings {
    fn default() -> Self {
        Self { favorite_groups: true, by_status: true, show_offline: false, show_elsewhere: true, collapsed: Vec::new() }
    }
}

/// One of your favorite friend groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FavoriteGroupInfo {
    /// The group's tag (`group_0`), used in the section key.
    pub name: String,
    pub title: String,
    /// User IDs in the group.
    pub members: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Stable, for remembering collapsed sections: `fav:group_0`, `status:busy`, `offline`, `elsewhere`.
    pub key: String,
    pub title: String,
    /// Indexes into the friends slice, in display order.
    pub members: Vec<usize>,
}

/// The four in-game statuses in VRChat's order (blue, green, orange, red).
const STATUSES: [(&str, &str); 4] = [("join me", "Join Me"), ("active", "Online"), ("ask me", "Ask Me"), ("busy", "Do Not Disturb")];

fn status_rank(status: &str) -> usize {
    STATUSES.iter().position(|(s, _)| *s == status).unwrap_or(1)
}

/// Sort key within a section: in VRChat by status, then elsewhere, then offline; then by name.
fn order_key(f: &Friend) -> (usize, String) {
    let rank = match f.presence {
        Presence::InGame { .. } => status_rank(&f.user.status),
        Presence::Website => STATUSES.len(),
        Presence::Offline => STATUSES.len() + 1,
    };
    (rank, f.user.display_name.to_lowercase())
}

pub fn sections(friends: &[&Friend], favorites: &[FavoriteGroupInfo], settings: &FriendsListSettings) -> Vec<Section> {
    let mut favs: Vec<Section> = favorites
        .iter()
        .map(|g| Section { key: format!("fav:{}", g.name), title: g.title.clone(), members: Vec::new() })
        .collect();
    let mut status: Vec<Section> =
        STATUSES.iter().map(|(s, t)| Section { key: format!("status:{s}"), title: t.to_string(), members: Vec::new() }).collect();
    let mut in_game = Section { key: "ingame".into(), title: "In VRChat".into(), members: Vec::new() };
    let mut offline = Section { key: "offline".into(), title: "Offline".into(), members: Vec::new() };
    let mut elsewhere = Section { key: "elsewhere".into(), title: "On another platform".into(), members: Vec::new() };

    for (i, f) in friends.iter().enumerate() {
        match f.presence {
            Presence::Offline if !settings.show_offline => continue,
            Presence::Offline => {
                offline.members.push(i);
                continue;
            }
            Presence::Website if !settings.show_elsewhere => continue,
            Presence::Website => {
                elsewhere.members.push(i);
                continue;
            }
            Presence::InGame { .. } => {}
        }
        if settings.favorite_groups {
            if let Some(g) = favorites.iter().position(|g| g.members.contains(&f.user.id)) {
                favs[g].members.push(i);
                continue;
            }
        }
        if settings.by_status {
            status[status_rank(&f.user.status)].members.push(i);
        } else {
            in_game.members.push(i);
        }
    }

    let mut out: Vec<Section> = Vec::new();
    out.extend(favs);
    out.extend(status);
    out.push(in_game);
    out.push(offline);
    out.push(elsewhere);
    out.retain(|s| !s.members.is_empty());
    for s in &mut out {
        s.members.sort_by_cached_key(|&i| order_key(friends[i]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::LimitedUser;

    fn friend(id: &str, name: &str, status: &str, presence: Presence) -> Friend {
        Friend { user: LimitedUser { id: id.into(), display_name: name.into(), status: status.into(), ..Default::default() }, presence }
    }

    fn game() -> Presence {
        Presence::InGame { location: "wrld_a:1".into() }
    }

    fn titles(friends: &[&Friend], s: &[Section]) -> Vec<(String, Vec<String>)> {
        s.iter().map(|s| (s.title.clone(), s.members.iter().map(|&i| friends[i].user.display_name.clone()).collect())).collect()
    }

    #[test]
    fn vrchat_order() {
        let all = [
            friend("1", "Zed", "busy", game()),
            friend("2", "amy", "active", game()),
            friend("3", "Bob", "join me", game()),
            friend("4", "Cat", "ask me", game()),
            friend("5", "Web", "active", Presence::Website),
            friend("6", "Gone", "offline", Presence::Offline),
            friend("7", "Fav", "busy", game()),
            friend("8", "FavWeb", "active", Presence::Website),
            friend("9", "Ann", "active", game()),
        ];
        let list: Vec<&Friend> = all.iter().collect();
        let favs = [FavoriteGroupInfo { name: "group_0".into(), title: "Besties".into(), members: ["7", "8"].map(String::from).into() }];

        let s = sections(&list, &favs, &FriendsListSettings::default());
        assert_eq!(
            titles(&list, &s),
            vec![
                ("Besties".into(), vec!["Fav".into()]),
                ("Join Me".into(), vec!["Bob".into()]),
                ("Online".into(), vec!["amy".into(), "Ann".into()]),
                ("Ask Me".into(), vec!["Cat".into()]),
                ("Do Not Disturb".into(), vec!["Zed".into()]),
                ("On another platform".into(), vec!["FavWeb".into(), "Web".into()]),
            ]
        );
        let no_elsewhere = FriendsListSettings { show_elsewhere: false, ..FriendsListSettings::default() };
        assert!(sections(&list, &favs, &no_elsewhere).iter().all(|s| s.key != "elsewhere"));

        let all_on = FriendsListSettings { favorite_groups: false, by_status: false, show_offline: true, show_elsewhere: true, collapsed: vec![] };
        let s = sections(&list, &favs, &all_on);
        let t = titles(&list, &s);
        assert_eq!(t.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["In VRChat", "Offline", "On another platform"]);
        // Without status sections, in-game friends still go blue, green, orange, red.
        assert_eq!(t[0].1, ["Bob", "amy", "Ann", "Cat", "Fav", "Zed"]);
        assert_eq!(t[2].1, ["FavWeb", "Web"]);
    }
}
