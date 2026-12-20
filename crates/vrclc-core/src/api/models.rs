//! The parts of VRChat's API responses VRC-LC uses. Unknown fields are ignored and
//! missing ones get defaults, so additions on VRChat's side don't break anything.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TwoFactorMethod {
    /// A code from an authenticator app.
    Totp,
    /// A code VRChat emails to the user.
    EmailOtp,
    /// One of the account's one-time recovery codes.
    RecoveryCode,
}

impl TwoFactorMethod {
    pub(crate) fn from_api(s: &str) -> Option<Self> {
        match s {
            "totp" => Some(Self::Totp),
            "emailOtp" => Some(Self::EmailOtp),
            "otp" => Some(Self::RecoveryCode),
            _ => None,
        }
    }
}

/// The signed-in user (`GET /auth/user`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CurrentUser {
    pub id: String,
    pub display_name: String,
    pub status: String,
    pub status_description: String,
    pub bio: String,
    pub current_avatar_thumbnail_image_url: String,
    /// The picture VRChat itself shows for you, already chosen (your VRChat+ icon or
    /// profile picture when you have one).
    #[serde(rename = "iconUrl")]
    pub icon_link: String,
    pub user_icon: String,
    pub profile_pic_override: String,
    pub profile_pic_override_thumbnail: String,
    /// The avatar you're wearing (`avtr_…`).
    pub current_avatar: String,
    pub allow_avatar_copying: bool,
    pub pronouns: String,
    pub bio_links: Vec<String>,
    pub home_location: String,
    pub date_joined: String,
    pub is_booping_enabled: bool,
    /// Hides which friends you share with others ("Show mutual friends" off).
    pub has_shared_connections_opt_out: bool,
    /// Hides your Discord connections.
    pub has_discord_friends_opt_out: bool,
    pub tags: Vec<String>,
    /// User IDs of every friend.
    pub friends: Vec<String>,
    pub online_friends: Vec<String>,
    pub active_friends: Vec<String>,
    pub offline_friends: Vec<String>,
}

impl CurrentUser {
    /// Your own small picture: the one VRChat picked, else icon, profile picture, or avatar.
    pub fn icon_url(&self) -> &str {
        [&self.icon_link, &self.user_icon, &self.profile_pic_override_thumbnail, &self.profile_pic_override, &self.current_avatar_thumbnail_image_url]
            .into_iter()
            .find(|u| !u.is_empty())
            .map(String::as_str)
            .unwrap_or("")
    }
}

/// Another user, as friend lists and profiles return them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LimitedUser {
    pub id: String,
    pub display_name: String,
    pub status: String,
    pub status_description: String,
    pub bio: String,
    /// `wrld_…:instance`, or a word such as `offline`, `private` or `traveling`.
    pub location: String,
    pub current_avatar_thumbnail_image_url: String,
    pub current_avatar_image_url: String,
    /// The picture VRChat shows next to the name, already chosen (friends lists have
    /// this instead of the separate icon and profile-picture fields).
    #[serde(rename = "iconUrl")]
    pub icon_link: String,
    /// A VRChat+ icon, shown instead of the avatar picture when set.
    pub user_icon: String,
    /// A VRChat+ profile picture, shown instead of the avatar picture when set.
    pub profile_pic_override: String,
    pub profile_pic_override_thumbnail: String,
    pub last_platform: String,
    /// Where they're signed in right now: `web`, `standalonewindows`, `android`, `ios`…
    pub platform: String,
    /// Includes trust-rank tags such as `system_trust_known`, and `language_…` tags.
    pub tags: Vec<String>,
    pub is_friend: bool,
    // Only in a full profile (`GET /users/{id}`).
    pub pronouns: String,
    pub bio_links: Vec<String>,
    /// `YYYY-MM-DD`.
    pub date_joined: String,
    /// ISO 8601 times; empty when hidden.
    pub last_login: String,
    pub last_activity: String,
    /// A VRChat+ profile banner.
    pub banner_url: String,
    pub badges: Vec<Badge>,
    /// "18+" when age verified.
    pub age_verification_status: String,
    pub allow_avatar_copying: bool,
    /// Your VRChat note on them.
    pub note: String,
}

/// A badge shown on a profile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Badge {
    pub badge_id: String,
    pub badge_name: String,
    pub badge_image_url: String,
    pub showcased: bool,
}

impl LimitedUser {
    /// The small picture VRChat shows next to the name: icon, profile picture, or avatar.
    pub fn icon_url(&self) -> &str {
        [
            &self.icon_link,
            &self.user_icon,
            &self.profile_pic_override_thumbnail,
            &self.profile_pic_override,
            &self.current_avatar_thumbnail_image_url,
            &self.current_avatar_image_url,
        ]
        .into_iter()
            .find(|u| !u.is_empty())
            .map(String::as_str)
            .unwrap_or("")
    }

    /// The big picture for a profile: profile picture, else avatar picture.
    pub fn picture_url(&self) -> &str {
        [&self.profile_pic_override, &self.current_avatar_image_url, &self.current_avatar_thumbnail_image_url]
            .into_iter()
            .find(|u| !u.is_empty())
            .map(String::as_str)
            .unwrap_or("")
    }

    /// Where someone who's online but not in VRChat is, in words.
    pub fn platform_name(&self) -> &'static str {
        match self.platform.as_str() {
            "web" | "" => "Website",
            "android" => "Mobile app (Android)",
            "ios" => "Mobile app (iPhone)",
            _ => "Another platform",
        }
    }

    /// Takes the live parts (status, place, platform) from a newer copy, such as a
    /// friends-list refresh, and fills in anything this copy is missing. Details only a
    /// full profile has (links, pronouns, dates) are kept.
    pub fn refresh_from(&mut self, newer: &LimitedUser) {
        self.display_name = newer.display_name.clone();
        self.status = newer.status.clone();
        self.status_description = newer.status_description.clone();
        self.location = newer.location.clone();
        self.platform = newer.platform.clone();
        if !newer.last_platform.is_empty() {
            self.last_platform = newer.last_platform.clone();
        }
        if !newer.tags.is_empty() {
            self.tags = newer.tags.clone();
        }
        for (mine, theirs) in [
            (&mut self.bio, &newer.bio),
            (&mut self.icon_link, &newer.icon_link),
            (&mut self.current_avatar_image_url, &newer.current_avatar_image_url),
            (&mut self.current_avatar_thumbnail_image_url, &newer.current_avatar_thumbnail_image_url),
            (&mut self.last_login, &newer.last_login),
            (&mut self.last_activity, &newer.last_activity),
        ] {
            if mine.is_empty() {
                *mine = theirs.clone();
            }
        }
    }

    /// Spoken languages from `language_eng`-style tags, as VRChat's three-letter codes.
    pub fn languages(&self) -> Vec<&str> {
        self.tags.iter().filter_map(|t| t.strip_prefix("language_")).collect()
    }

    /// The trust rank shown on profiles, from the user's tags.
    pub fn trust_rank(&self) -> &'static str {
        let has = |t: &str| self.tags.iter().any(|x| x == t);
        if has("system_trust_veteran") {
            "Trusted User"
        } else if has("system_trust_trusted") {
            "Known User"
        } else if has("system_trust_known") {
            "User"
        } else if has("system_trust_basic") {
            "New User"
        } else {
            "Visitor"
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct World {
    pub id: String,
    pub name: String,
    pub author_id: String,
    pub author_name: String,
    pub description: String,
    pub capacity: u32,
    pub image_url: String,
    pub thumbnail_image_url: String,
    pub occupants: u32,
    pub visits: u64,
    pub favorites: u64,
    pub tags: Vec<String>,
    /// Public instances right now, as `[instance id, people in it]` pairs.
    #[serde(deserialize_with = "lenient_instances")]
    pub instances: Vec<(String, u32)>,
    pub release_status: String,
    pub recommended_capacity: u32,
    pub public_occupants: u32,
    pub private_occupants: u32,
    pub heat: u32,
    pub popularity: u32,
    /// ISO 8601 times, or `none` when never.
    #[serde(rename = "created_at")]
    pub created_at: String,
    #[serde(rename = "updated_at")]
    pub updated_at: String,
    pub publication_date: String,
    pub labs_publication_date: String,
    pub unity_packages: Vec<UnityPackage>,
}

/// One build of a world or avatar.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UnityPackage {
    /// `standalonewindows`, `android`, `ios`.
    pub platform: String,
    /// Avatars: `Excellent`, `Good`, `Medium`, `Poor`, `VeryPoor`, when VRChat says.
    pub performance_rating: String,
    /// The build's file (`…/file/file_x/N/file`), for its download size.
    pub asset_url: String,
}

/// Platforms in words, each once, PC first: "PC, Android".
pub fn platform_list(packages: &[UnityPackage]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for (key, word) in [("standalonewindows", "PC"), ("android", "Android"), ("ios", "iOS")] {
        if packages.iter().any(|p| p.platform == key) {
            out.push(word);
        }
    }
    out.join(", ")
}

/// Tags the author gave a world or avatar (`author_tag_cozy` becomes `cozy`).
pub fn author_tags(tags: &[String]) -> Vec<&str> {
    tags.iter().filter_map(|t| t.strip_prefix("author_tag_")).collect()
}

/// Reads `[[id, count], ...]`, skipping any entry that isn't shaped like that.
fn lenient_instances<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(String, u32)>, D::Error> {
    let raw: Vec<serde_json::Value> = Vec::deserialize(d).unwrap_or_default();
    Ok(raw
        .iter()
        .filter_map(|v| {
            let a = v.as_array()?;
            Some((a.first()?.as_str()?.to_string(), a.get(1).and_then(|n| n.as_u64()).unwrap_or(0) as u32))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_picture_is_the_one_vrchat_picked() {
        let me: CurrentUser = serde_json::from_str(
            r#"{"id":"usr_me","iconUrl":"https://api.vrchat.cloud/api/1/file/file_icon/1","currentAvatarThumbnailImageUrl":"https://api.vrchat.cloud/api/1/image/file_avatar/1/256"}"#,
        )
        .unwrap();
        assert_eq!(me.icon_url(), "https://api.vrchat.cloud/api/1/file/file_icon/1");
        let plain = CurrentUser { current_avatar_thumbnail_image_url: "https://x/avatar".into(), ..Default::default() };
        assert_eq!(plain.icon_url(), "https://x/avatar", "no icon: the avatar");
    }
}
