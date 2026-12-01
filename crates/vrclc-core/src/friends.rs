//! The friends list and how pipeline events change it.

use std::collections::HashMap;

use crate::api::LimitedUser;
use crate::pipeline::PipelineEvent;

/// Where a friend is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    /// In the game. `location` is `wrld_…:…`, `private`, or `traveling`.
    InGame { location: String },
    /// Online on the website or app, not in the game.
    Website,
    Offline,
}

impl Presence {
    /// Sort order: in game first, then website, then offline.
    fn rank(&self) -> u8 {
        match self {
            Presence::InGame { .. } => 0,
            Presence::Website => 1,
            Presence::Offline => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Friend {
    pub user: LimitedUser,
    pub presence: Presence,
}

/// A change worth showing in the friends feed.
#[derive(Debug, Clone, PartialEq)]
pub enum FriendChange {
    CameOnline { user_id: String, name: String, location: String },
    WentOffline { user_id: String, name: String },
    Moved { user_id: String, name: String, location: String },
    StatusChanged { user_id: String, name: String, status: String, description: String },
    Added { user_id: String, name: String },
    Removed { user_id: String, name: String },
    /// Switched avatar; `picture` is the new avatar's thumbnail (UI-DATA-01).
    AvatarChanged { user_id: String, name: String, picture: String },
    BioChanged { user_id: String, name: String, bio: String },
}

#[derive(Debug, Default, Clone)]
pub struct Friends {
    by_id: HashMap<String, Friend>,
}

fn presence_from_location(location: &str, online_list: bool) -> Presence {
    match location {
        "" | "offline" if online_list => Presence::Website,
        "" | "offline" => Presence::Offline,
        loc => Presence::InGame { location: loc.to_string() },
    }
}

impl Friends {
    /// Builds the list from the API's online and offline friend lists.
    pub fn from_lists(online: Vec<LimitedUser>, offline: Vec<LimitedUser>) -> Self {
        let mut by_id = HashMap::new();
        for (users, online_list) in [(offline, false), (online, true)] {
            for user in users {
                let presence = presence_from_location(&user.location, online_list);
                by_id.insert(user.id.clone(), Friend { user, presence });
            }
        }
        Self { by_id }
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub fn get(&self, user_id: &str) -> Option<&Friend> {
        self.by_id.get(user_id)
    }

    /// In game first, then website, then offline; alphabetical within each.
    pub fn sorted(&self) -> Vec<&Friend> {
        let mut v: Vec<&Friend> = self.by_id.values().collect();
        v.sort_by(|a, b| {
            a.presence
                .rank()
                .cmp(&b.presence.rank())
                .then_with(|| a.user.display_name.to_lowercase().cmp(&b.user.display_name.to_lowercase()))
        });
        v
    }

    pub fn count_in_game(&self) -> usize {
        self.by_id.values().filter(|f| matches!(f.presence, Presence::InGame { .. })).count()
    }

    /// Like [`Friends::apply`], but a profile update can report several changes at once
    /// (status, avatar, bio).
    pub fn apply_all(&mut self, event: &PipelineEvent) -> Vec<FriendChange> {
        let PipelineEvent::FriendUpdate { user_id, user: Some(user) } = event else {
            return self.apply(event).into_iter().collect();
        };
        let Some(old) = self.by_id.get(user_id).map(|f| f.user.clone()) else { return Vec::new() };
        let mut changes: Vec<FriendChange> = self.apply(event).into_iter().collect();
        let name = user.display_name.clone();
        let picture = |u: &LimitedUser| if u.current_avatar_thumbnail_image_url.is_empty() { u.current_avatar_image_url.clone() } else { u.current_avatar_thumbnail_image_url.clone() };
        let (was, now) = (picture(&old), picture(user));
        if !now.is_empty() && !was.is_empty() && was != now {
            changes.push(FriendChange::AvatarChanged { user_id: user_id.clone(), name: name.clone(), picture: now });
        }
        if old.bio != user.bio && !(old.bio.is_empty() && user.bio.is_empty()) {
            changes.push(FriendChange::BioChanged { user_id: user_id.clone(), name, bio: user.bio.clone() });
        }
        changes
    }

    /// Applies a pipeline event. Returns the change, if it's one people care about.
    pub fn apply(&mut self, event: &PipelineEvent) -> Option<FriendChange> {
        match event {
            PipelineEvent::FriendOnline { user_id, user, location } => {
                let f = self.upsert(user_id, user.as_ref());
                f.presence = presence_from_location(location, true);
                Some(FriendChange::CameOnline { user_id: user_id.clone(), name: f.user.display_name.clone(), location: location.clone() })
            }
            PipelineEvent::FriendActive { user_id, user } => {
                let f = self.upsert(user_id, user.as_ref());
                let was_in_game = matches!(f.presence, Presence::InGame { .. });
                f.presence = Presence::Website;
                // Leaving the game for the website reads as going offline from the game.
                was_in_game.then(|| FriendChange::WentOffline { user_id: user_id.clone(), name: f.user.display_name.clone() })
            }
            PipelineEvent::FriendOffline { user_id } => {
                let f = self.by_id.get_mut(user_id)?;
                let was_offline = f.presence == Presence::Offline;
                f.presence = Presence::Offline;
                (!was_offline).then(|| FriendChange::WentOffline { user_id: user_id.clone(), name: f.user.display_name.clone() })
            }
            PipelineEvent::FriendLocation { user_id, user, location, traveling_to } => {
                let f = self.upsert(user_id, user.as_ref());
                // While traveling, the destination is the interesting part.
                let shown = if location == "traveling" && !traveling_to.is_empty() { traveling_to } else { location };
                let new = presence_from_location(shown, true);
                if f.presence == new {
                    return None;
                }
                f.presence = new;
                Some(FriendChange::Moved { user_id: user_id.clone(), name: f.user.display_name.clone(), location: shown.clone() })
            }
            PipelineEvent::FriendUpdate { user_id, user } => {
                let user = user.as_ref()?;
                let f = self.by_id.get_mut(user_id)?;
                let changed = f.user.status != user.status || f.user.status_description != user.status_description;
                let location = std::mem::take(&mut f.user.location);
                f.user = user.clone();
                f.user.location = location;
                changed.then(|| FriendChange::StatusChanged {
                    user_id: user_id.clone(),
                    name: user.display_name.clone(),
                    status: user.status.clone(),
                    description: user.status_description.clone(),
                })
            }
            PipelineEvent::FriendAdded { user_id, user } => {
                let f = self.upsert(user_id, user.as_ref());
                Some(FriendChange::Added { user_id: user_id.clone(), name: f.user.display_name.clone() })
            }
            PipelineEvent::FriendRemoved { user_id } => {
                let f = self.by_id.remove(user_id)?;
                Some(FriendChange::Removed { user_id: user_id.clone(), name: f.user.display_name })
            }
            _ => None,
        }
    }

    fn upsert(&mut self, user_id: &str, user: Option<&LimitedUser>) -> &mut Friend {
        let f = self.by_id.entry(user_id.to_string()).or_insert_with(|| Friend {
            user: LimitedUser { id: user_id.to_string(), display_name: user_id.to_string(), ..Default::default() },
            presence: Presence::Offline,
        });
        if let Some(u) = user {
            f.user = u.clone();
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str, name: &str, location: &str) -> LimitedUser {
        LimitedUser { id: id.into(), display_name: name.into(), location: location.into(), status: "active".into(), ..Default::default() }
    }

    #[test]
    fn builds_and_sorts() {
        let f = Friends::from_lists(
            vec![user("usr_b", "bee", "wrld_x:1"), user("usr_w", "Web", "offline")],
            vec![user("usr_a", "Ann", "offline")],
        );
        let names: Vec<_> = f.sorted().iter().map(|f| f.user.display_name.as_str()).collect();
        assert_eq!(names, ["bee", "Web", "Ann"]);
        assert_eq!(f.get("usr_w").unwrap().presence, Presence::Website);
        assert_eq!(f.count_in_game(), 1);
    }

    #[test]
    fn follows_pipeline_events() {
        let mut f = Friends::from_lists(vec![], vec![user("usr_a", "Ann", "offline")]);
        let change = f.apply(&PipelineEvent::FriendOnline { user_id: "usr_a".into(), user: None, location: "wrld_x:1".into() });
        assert!(matches!(change, Some(FriendChange::CameOnline { name, .. }) if name == "Ann"));

        let traveling = PipelineEvent::FriendLocation { user_id: "usr_a".into(), user: None, location: "traveling".into(), traveling_to: "wrld_y:2".into() };
        assert!(matches!(f.apply(&traveling), Some(FriendChange::Moved { location, .. }) if location == "wrld_y:2"));
        // Arriving where they were traveling to isn't a second move.
        let arrived = PipelineEvent::FriendLocation { user_id: "usr_a".into(), user: None, location: "wrld_y:2".into(), traveling_to: String::new() };
        assert_eq!(f.apply(&arrived), None);

        let mut busy = user("usr_a", "Ann", "");
        busy.status = "busy".into();
        busy.status_description = "working".into();
        let change = f.apply(&PipelineEvent::FriendUpdate { user_id: "usr_a".into(), user: Some(busy) });
        assert!(matches!(change, Some(FriendChange::StatusChanged { status, .. }) if status == "busy"));
        assert_eq!(f.get("usr_a").unwrap().presence, Presence::InGame { location: "wrld_y:2".into() }, "an update keeps the location");

        assert!(matches!(f.apply(&PipelineEvent::FriendOffline { user_id: "usr_a".into() }), Some(FriendChange::WentOffline { .. })));
        assert_eq!(f.apply(&PipelineEvent::FriendOffline { user_id: "usr_a".into() }), None, "already offline");

        assert!(matches!(f.apply(&PipelineEvent::FriendRemoved { user_id: "usr_a".into() }), Some(FriendChange::Removed { .. })));
        assert!(f.is_empty());
        assert_eq!(f.apply(&PipelineEvent::FriendOffline { user_id: "usr_a".into() }), None, "unknown user");
    }

    #[test]
    fn reports_avatar_and_bio_changes() {
        let mut f = Friends::default();
        let mut u = LimitedUser { id: "usr_a".into(), display_name: "Ann".into(), bio: "hi".into(), current_avatar_thumbnail_image_url: "https://x/1".into(), ..Default::default() };
        f.apply(&PipelineEvent::FriendOnline { user_id: "usr_a".into(), user: Some(u.clone()), location: "wrld_x:1".into() });
        u.bio = "hello".into();
        u.current_avatar_thumbnail_image_url = "https://x/2".into();
        let changes = f.apply_all(&PipelineEvent::FriendUpdate { user_id: "usr_a".into(), user: Some(u) });
        assert!(changes.iter().any(|c| matches!(c, FriendChange::AvatarChanged { picture, .. } if picture == "https://x/2")));
        assert!(changes.iter().any(|c| matches!(c, FriendChange::BioChanged { bio, .. } if bio == "hello")));
        assert!(!changes.iter().any(|c| matches!(c, FriendChange::StatusChanged { .. })));
    }
}
