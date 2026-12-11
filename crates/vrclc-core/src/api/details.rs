//! Data for the details views (UI-DET, UI-DATA): raw JSON, a person's groups, worlds,
//! avatars, shared favorites and mutual friends, notes, download sizes, and group extras.
//! Endpoints follow the community API documentation.

use percent_encoding::utf8_percent_encode;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiError, ApiResult, Avatar, FavoritedThing, LimitedWorld, URI_COMPONENT, decode};

pub(super) fn enc(id: &str) -> String {
    utf8_percent_encode(id, URI_COMPONENT).to_string()
}

/// The group someone shows on their profile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepresentedGroup {
    pub group_id: String,
    pub name: String,
    pub short_code: String,
    pub discriminator: String,
    pub icon_url: String,
    pub banner_url: String,
    pub member_count: u32,
    pub owner_id: String,
}

/// Someone's profile page (`GET /profile/{id}`). VRChat moved bios, links and languages
/// here from the user record in late 2026; the user record no longer carries them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PublicProfile {
    pub id: String,
    pub bio: String,
    pub bio_links: Vec<String>,
    pub pronouns: String,
    /// As VRChat sends them; see [`PublicProfile::language_codes`].
    pub languages: Vec<String>,
    pub represented_group: Option<ProfileGroupRef>,
    /// Their public world favorite groups.
    pub world_favorite_lists: Vec<WorldFavoriteList>,
}

impl PublicProfile {
    /// Three-letter codes (`eng`), whether VRChat sends `eng` or `language_eng`.
    pub fn language_codes(&self) -> Vec<String> {
        self.languages.iter().map(|l| l.strip_prefix("language_").unwrap_or(l).to_string()).collect()
    }

    /// The `languages` value to send back, in the same style VRChat sent.
    pub fn languages_for_update(&self, codes: &[String]) -> Vec<String> {
        let prefixed = self.languages.iter().any(|l| l.starts_with("language_"));
        codes.iter().map(|c| if prefixed { format!("language_{c}") } else { c.clone() }).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileGroupRef {
    pub id: String,
    pub name: String,
    pub icon_url: String,
    pub banner_url: String,
}

/// A public world favorite group on someone's profile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorldFavoriteList {
    pub id: String,
    pub name: String,
    pub count: u32,
    pub thumbnails: Vec<String>,
}

/// One of someone's groups (`users/{id}/groups`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserGroup {
    pub group_id: String,
    pub name: String,
    pub short_code: String,
    pub discriminator: String,
    pub icon_url: String,
    pub member_count: u32,
    pub owner_id: String,
    pub is_representing: bool,
}

/// A friend you share with someone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MutualFriend {
    pub id: String,
    pub display_name: String,
    pub icon_url: String,
    pub status: String,
    pub status_description: String,
}

/// How many favorites each group may hold, by kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FavoriteLimitsPerGroup {
    pub friend: u32,
    pub world: u32,
    pub avatar: u32,
    pub vrc_plus_world: u32,
}

impl Default for FavoriteLimitsPerGroup {
    /// VRChat's usual limits, used until the real ones are loaded.
    fn default() -> Self {
        Self { friend: 150, world: 100, avatar: 50, vrc_plus_world: 100 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FavoriteLimits {
    pub max_favorites_per_group: FavoriteLimitsPerGroup,
}

#[derive(Debug, Clone, Default, PartialEq)]
#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupRole {
    pub id: String,
    pub name: String,
    pub description: String,
    /// `group-…` permission names; `*` means every permission (the owner's role).
    pub permissions: Vec<String>,
    pub order: i64,
    pub is_self_assignable: bool,
    pub is_added_on_join: bool,
    /// The role VRChat made with the group; it can't be removed.
    pub is_management_role: bool,
    pub default_role: bool,
    pub requires_two_factor: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupAnnouncement {
    pub title: String,
    pub text: String,
}

/// One of your blocks, mutes or other moderations of a player (UI-PAGE-SOCIAL-04).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerModeration {
    pub id: String,
    /// `block`, `mute`, `unmute`, `muteChat`, `unmuteChat`, `hideAvatar`, `showAvatar`…
    #[serde(rename = "type")]
    pub kind: String,
    pub source_display_name: String,
    pub source_user_id: String,
    pub target_display_name: String,
    pub target_user_id: String,
    pub created: String,
}

/// The file ID and version in an asset link (`…/file/file_x/12/file`).
pub fn file_ref(asset_url: &str) -> Option<(String, u32)> {
    let rest = &asset_url[asset_url.find("/file/")? + 6..];
    let mut parts = rest.split('/');
    let id = parts.next()?.to_string();
    let version = parts.next()?.parse().ok()?;
    id.starts_with("file_").then_some((id, version))
}

impl ApiClient {
    /// Any GET, as raw JSON.
    pub async fn get_json(&self, path: &str, query: &[(&str, String)]) -> ApiResult<serde_json::Value> {
        decode(self.send(|| self.request(Method::GET, path).query(query)).await?).await
    }

    /// A GET decoded into `T`, plus the raw JSON (for the JSON tab).
    pub async fn get_with_json<T: DeserializeOwned>(&self, path: &str) -> ApiResult<(T, serde_json::Value)> {
        let json = self.get_json(path, &[]).await?;
        let typed = serde_json::from_value(json.clone()).map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok((typed, json))
    }

    pub async fn user_with_json(&self, user_id: &str) -> ApiResult<(super::LimitedUser, serde_json::Value)> {
        self.get_with_json(&format!("users/{}", enc(user_id))).await
    }

    pub async fn world_with_json(&self, world_id: &str) -> ApiResult<(super::World, serde_json::Value)> {
        self.get_with_json(&format!("worlds/{}", enc(world_id))).await
    }

    pub async fn avatar_with_json(&self, avatar_id: &str) -> ApiResult<(Avatar, serde_json::Value)> {
        self.get_with_json(&format!("avatars/{}", enc(avatar_id))).await
    }

    /// Someone's profile page: bio, links, languages, public favorite lists.
    pub async fn public_profile(&self, user_id: &str, as_self: bool) -> ApiResult<PublicProfile> {
        let path = format!("profile/{}", enc(user_id));
        let q = [("withGroupsAndWorlds", "true"), ("asSelf", if as_self { "true" } else { "false" })];
        decode(self.send(|| self.request(Method::GET, &path).query(&q)).await?).await
    }

    /// [`Self::public_profile`] plus the response as VRChat sent it, for the JSON tab.
    pub async fn public_profile_with_json(&self, user_id: &str, as_self: bool) -> ApiResult<(PublicProfile, serde_json::Value)> {
        let path = format!("profile/{}", enc(user_id));
        let q = [("withGroupsAndWorlds", "true".to_string()), ("asSelf", as_self.to_string())];
        let json = self.get_json(&path, &q).await?;
        let typed = serde_json::from_value(json.clone()).map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok((typed, json))
    }

    /// Changes your own profile page (bio, bioLinks, languages…).
    pub async fn update_public_profile(&self, my_id: &str, changes: &serde_json::Value) -> ApiResult<PublicProfile> {
        let path = format!("profile/{}", enc(my_id));
        decode(self.send(|| self.request(Method::PUT, &path).json(changes)).await?).await
    }

    /// The group someone shows on their profile; `None` if they show none.
    pub async fn represented_group(&self, user_id: &str) -> ApiResult<Option<RepresentedGroup>> {
        let g: RepresentedGroup = decode(self.send(|| self.request(Method::GET, &format!("users/{}/groups/represented", enc(user_id)))).await?).await?;
        Ok((!g.group_id.is_empty()).then_some(g))
    }

    pub async fn user_groups(&self, user_id: &str) -> ApiResult<Vec<UserGroup>> {
        decode(self.send(|| self.request(Method::GET, &format!("users/{}/groups", enc(user_id)))).await?).await
    }

    /// Someone's published worlds, newest update first.
    pub async fn user_worlds(&self, user_id: &str) -> ApiResult<Vec<LimitedWorld>> {
        let q = [
            ("userId", user_id.to_string()),
            ("releaseStatus", "public".to_string()),
            ("sort", "updated".to_string()),
            ("order", "descending".to_string()),
            ("n", "100".to_string()),
        ];
        decode(self.send(|| self.request(Method::GET, "worlds").query(&q)).await?).await
    }

    /// Someone's public avatars. VRChat may refuse this for other people.
    pub async fn user_avatars(&self, user_id: &str) -> ApiResult<Vec<Avatar>> {
        let q = [("userId", user_id.to_string()), ("releaseStatus", "public".to_string()), ("n", "100".to_string())];
        decode(self.send(|| self.request(Method::GET, "avatars").query(&q)).await?).await
    }

    /// The favorite worlds someone shares.
    pub async fn user_favorite_worlds(&self, user_id: &str) -> ApiResult<Vec<FavoritedThing>> {
        let q = [("userId", user_id.to_string()), ("n", "100".to_string())];
        decode(self.send(|| self.request(Method::GET, "worlds/favorites").query(&q)).await?).await
    }

    /// Friends you share with someone (up to 1000).
    pub async fn mutual_friends(&self, user_id: &str) -> ApiResult<Vec<MutualFriend>> {
        let path = format!("users/{}/mutuals/friends", enc(user_id));
        let mut all = Vec::new();
        loop {
            let q = [("n", "100".to_string()), ("offset", all.len().to_string())];
            let page: Vec<MutualFriend> = decode(self.send(|| self.request(Method::GET, &path).query(&q)).await?).await?;
            let done = page.len() < 100;
            all.extend(page);
            if done || all.len() >= 1000 {
                return Ok(all);
            }
        }
    }

    /// Groups whose name or short code matches.
    pub async fn search_groups(&self, query: &str, n: usize) -> ApiResult<Vec<super::Group>> {
        let q = [("query", query.to_string()), ("n", n.min(100).to_string())];
        decode(self.send(|| self.request(Method::GET, "groups").query(&q)).await?).await
    }

    pub async fn player_moderations(&self) -> ApiResult<Vec<PlayerModeration>> {
        decode(self.send(|| self.request(Method::GET, "auth/user/playermoderations")).await?).await
    }

    /// Undoes one moderation (e.g. unblocks).
    pub async fn unmoderate(&self, user_id: &str, kind: &str) -> ApiResult<()> {
        let body = serde_json::json!({ "moderated": user_id, "type": kind });
        self.send(|| self.request(Method::PUT, "auth/user/unplayermoderate").json(&body)).await?;
        Ok(())
    }

    /// Renames a favorite group or changes who can see it (`public`, `friends`, `private`).
    pub async fn update_favorite_group(&self, kind: &str, name: &str, my_id: &str, display_name: Option<&str>, visibility: Option<&str>) -> ApiResult<()> {
        let mut body = serde_json::json!({});
        if let Some(d) = display_name {
            body["displayName"] = d.into();
        }
        if let Some(v) = visibility {
            body["visibility"] = v.into();
        }
        let path = format!("favorite/group/{}/{}/{}", enc(kind), enc(name), enc(my_id));
        self.send(|| self.request(Method::PUT, &path).json(&body)).await?;
        Ok(())
    }

    /// Changes fields of your own profile (UI-OWN-01). `changes` holds only what changes,
    /// with VRChat's field names (`bio`, `pronouns`, `isBoopingEnabled`…).
    pub async fn update_me(&self, my_id: &str, changes: &serde_json::Value) -> ApiResult<super::CurrentUser> {
        let path = format!("users/{}", enc(my_id));
        decode(self.send(|| self.request(Method::PUT, &path).json(changes)).await?).await
    }

    /// Removes someone from your friends list.
    pub async fn unfriend(&self, user_id: &str) -> ApiResult<()> {
        self.send(|| self.request(Method::DELETE, &format!("auth/user/friends/{}", enc(user_id)))).await?;
        Ok(())
    }

    /// Sets your VRChat note on someone (empty clears it).
    pub async fn set_user_note(&self, user_id: &str, note: &str) -> ApiResult<()> {
        let body = serde_json::json!({ "targetUserId": user_id, "note": note });
        self.send(|| self.request(Method::POST, "userNotes").json(&body)).await?;
        Ok(())
    }

    pub async fn favorite_limits(&self) -> ApiResult<FavoriteLimits> {
        decode(self.send(|| self.request(Method::GET, "auth/user/favoritelimits")).await?).await
    }

    /// The size in bytes of one version of a file (a world or avatar build).
    pub async fn file_size(&self, file_id: &str, version: u32) -> ApiResult<Option<u64>> {
        let json = self.get_json(&format!("file/{}", enc(file_id)), &[]).await?;
        let size = json
            .get("versions")
            .and_then(|v| v.as_array())
            .and_then(|vs| vs.iter().find(|v| v.get("version").and_then(|n| n.as_u64()) == Some(version as u64)))
            .and_then(|v| v.pointer("/file/sizeInBytes"))
            .and_then(|s| s.as_u64());
        Ok(size)
    }

    pub async fn group_json(&self, group_id: &str) -> ApiResult<serde_json::Value> {
        self.get_json(&format!("groups/{}", enc(group_id)), &[("includeRoles", "true".into())]).await
    }

    pub async fn group_announcement(&self, group_id: &str) -> ApiResult<Option<GroupAnnouncement>> {
        let v = self.get_json(&format!("groups/{}/announcement", enc(group_id)), &[]).await?;
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let a = GroupAnnouncement { title: text("title"), text: text("text") };
        Ok((!a.title.is_empty() || !a.text.is_empty()).then_some(a))
    }

    pub async fn group_roles(&self, group_id: &str) -> ApiResult<Vec<GroupRole>> {
        let v = self.get_json(&format!("groups/{}/roles", enc(group_id)), &[]).await?;
        let mut roles: Vec<GroupRole> = v
            .as_array()
            .map(|a| a.iter().filter_map(|r| serde_json::from_value::<GroupRole>(r.clone()).ok()).filter(|r| !r.id.is_empty()).collect())
            .unwrap_or_default();
        roles.sort_by_key(|r| r.order);
        Ok(roles)
    }

    /// Picture links in one of a group's galleries.
    pub async fn group_gallery_images(&self, group_id: &str, gallery_id: &str) -> ApiResult<Vec<String>> {
        let v = self.get_json(&format!("groups/{}/galleries/{}", enc(group_id), enc(gallery_id)), &[("n", "100".into())]).await?;
        Ok(v.as_array()
            .map(|a| a.iter().filter_map(|i| i.get("imageUrl")?.as_str().map(str::to_string)).collect())
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_refs() {
        assert_eq!(file_ref("https://api.vrchat.cloud/api/1/file/file_ab-12/7/file"), Some(("file_ab-12".into(), 7)));
        assert_eq!(file_ref("https://example.com/x"), None);
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn reads_a_profile() {
        let p: PublicProfile = serde_json::from_str(r#"{"id":"usr_x","bio":"hi\nthere","bioLinks":["https://a"],"languages":["language_eng"],
            "representedGroup":null,"worldFavoriteLists":[{"id":"fvgrp_1","name":"Chill","count":3,"thumbnails":[]}],"extra":1}"#).unwrap();
        assert_eq!(p.bio, "hi\nthere");
        assert_eq!(p.language_codes(), ["eng"]);
        assert_eq!(p.languages_for_update(&["jpn".into()]), ["language_jpn"]);
        assert_eq!(p.world_favorite_lists[0].count, 3);
        let bare = PublicProfile { languages: vec!["eng".into()], ..Default::default() };
        assert_eq!(bare.languages_for_update(&["jpn".into()]), ["jpn"]);
    }
}
