//! Groups: yours, their details, posts, members and moderation.
//! Endpoints follow the community API documentation; shapes that vary are read leniently.

use percent_encoding::utf8_percent_encode;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiResult, URI_COMPONENT, decode};

/// A group you belong to, as your membership list returns it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MyGroup {
    pub group_id: String,
    pub name: String,
    pub short_code: String,
    pub discriminator: String,
    pub member_count: u32,
    pub is_representing: bool,
    pub icon_url: String,
    pub banner_url: String,
    /// Who can see you're in it: "visible", "friends" or "hidden".
    pub member_visibility: String,
}

impl MyGroup {
    /// VRChat only lets you show a group on your profile if your membership in it is public
    /// (others are refused with an error). Unknown counts as allowed.
    pub fn can_represent(&self) -> bool {
        matches!(self.member_visibility.as_str(), "visible" | "")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub short_code: String,
    pub discriminator: String,
    pub description: String,
    pub rules: String,
    pub member_count: u32,
    pub online_member_count: u32,
    pub owner_id: String,
    pub icon_url: String,
    pub banner_url: String,
    /// `default` (public) or `private`.
    pub privacy: String,
    /// `open`, `request`, `invite` or `closed`.
    pub join_state: String,
    pub created_at: String,
    /// Three-letter codes, like user language tags.
    pub languages: Vec<String>,
    pub links: Vec<String>,
}

/// A member (or banned user) of a group.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupMember {
    pub user_id: String,
    pub display_name: String,
    /// When they joined (members) or were banned (bans), as the API wrote it.
    pub since: String,
    /// Their picture, when the listing includes one.
    pub picture_url: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupPost {
    pub id: String,
    /// `group` (members only) or `public`.
    pub visibility: String,
    pub title: String,
    pub text: String,
    pub created_at: String,
}

pub(super) fn member_from(v: &serde_json::Value) -> Option<GroupMember> {
    let user_id = v.get("userId").and_then(|x| x.as_str()).or_else(|| v.pointer("/user/id").and_then(|x| x.as_str()))?;
    let display_name = v.pointer("/user/displayName").and_then(|x| x.as_str()).unwrap_or(user_id);
    let since = ["bannedAt", "joinedAt", "createdAt"].iter().find_map(|k| v.get(*k).and_then(|x| x.as_str())).unwrap_or("");
    let picture_url = ["iconUrl", "profilePicOverride", "thumbnailUrl", "currentAvatarThumbnailImageUrl"]
        .iter()
        .find_map(|k| v.pointer(&format!("/user/{k}")).and_then(|x| x.as_str()).filter(|s| !s.is_empty()))
        .unwrap_or("");
    Some(GroupMember {
        user_id: user_id.to_string(),
        display_name: display_name.to_string(),
        since: since.to_string(),
        picture_url: picture_url.to_string(),
    })
}

const PAGE: usize = 100;

impl ApiClient {
    pub async fn my_groups(&self, user_id: &str) -> ApiResult<Vec<MyGroup>> {
        let path = format!("users/{}/groups", utf8_percent_encode(user_id, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    pub async fn group(&self, group_id: &str) -> ApiResult<Group> {
        let path = format!("groups/{}", utf8_percent_encode(group_id, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    /// One page of members, starting at `offset`.
    pub async fn group_members(&self, group_id: &str, offset: usize) -> ApiResult<Vec<GroupMember>> {
        let path = format!("groups/{}/members", utf8_percent_encode(group_id, URI_COMPONENT));
        let q = [("n", PAGE.to_string()), ("offset", offset.to_string())];
        let raw: Vec<serde_json::Value> = decode(self.send(|| self.request(Method::GET, &path).query(&q)).await?).await?;
        Ok(raw.iter().filter_map(member_from).collect())
    }

    /// Banned users (needs moderation rights in the group). One page from `offset`.
    pub async fn group_bans(&self, group_id: &str, offset: usize) -> ApiResult<Vec<GroupMember>> {
        let path = format!("groups/{}/bans", utf8_percent_encode(group_id, URI_COMPONENT));
        let q = [("n", PAGE.to_string()), ("offset", offset.to_string())];
        let raw: Vec<serde_json::Value> = decode(self.send(|| self.request(Method::GET, &path).query(&q)).await?).await?;
        Ok(raw.iter().filter_map(member_from).collect())
    }

    /// Recent posts. The response is either a list or `{"posts": [...]}`.
    pub async fn group_posts(&self, group_id: &str) -> ApiResult<Vec<GroupPost>> {
        let path = format!("groups/{}/posts", utf8_percent_encode(group_id, URI_COMPONENT));
        let q = [("n", "20"), ("offset", "0")];
        let raw: serde_json::Value = decode(self.send(|| self.request(Method::GET, &path).query(&q)).await?).await?;
        let list = raw.get("posts").unwrap_or(&raw).as_array().cloned().unwrap_or_default();
        Ok(list
            .iter()
            .map(|p| GroupPost {
                id: p.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                visibility: p.get("visibility").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                title: p.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                text: p.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                created_at: p.get("createdAt").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            })
            .collect())
    }

    pub async fn ban_from_group(&self, group_id: &str, user_id: &str) -> ApiResult<()> {
        let path = format!("groups/{}/bans", utf8_percent_encode(group_id, URI_COMPONENT));
        let body = serde_json::json!({ "userId": user_id });
        self.send(|| self.request(Method::POST, &path).json(&body)).await?;
        Ok(())
    }

    pub async fn unban_from_group(&self, group_id: &str, user_id: &str) -> ApiResult<()> {
        let path = format!("groups/{}/bans/{}", utf8_percent_encode(group_id, URI_COMPONENT), utf8_percent_encode(user_id, URI_COMPONENT));
        self.send(|| self.request(Method::DELETE, &path)).await?;
        Ok(())
    }

    /// Shows (or stops showing) this group on your profile.
    /// Who can see you're a member of a group: "visible", "friends" or "hidden".
    pub async fn set_membership_visibility(&self, group_id: &str, user_id: &str, visibility: &str) -> ApiResult<()> {
        let path = format!("groups/{}/members/{}", utf8_percent_encode(group_id, URI_COMPONENT), utf8_percent_encode(user_id, URI_COMPONENT));
        let body = serde_json::json!({ "visibility": visibility });
        self.send(|| self.request(Method::PUT, &path).json(&body)).await?;
        Ok(())
    }

    /// Your subscriptions to a group's posts and its event announcements (`None` leaves
    /// that one as it is).
    pub async fn set_group_subscriptions(&self, group_id: &str, user_id: &str, posts: Option<bool>, events: Option<bool>) -> ApiResult<()> {
        let path = format!("groups/{}/members/{}", utf8_percent_encode(group_id, URI_COMPONENT), utf8_percent_encode(user_id, URI_COMPONENT));
        let mut body = serde_json::Map::new();
        if let Some(on) = posts {
            body.insert("isSubscribedToAnnouncements".into(), on.into());
        }
        if let Some(on) = events {
            body.insert("isSubscribedToEventAnnouncements".into(), on.into());
        }
        let body = serde_json::Value::Object(body);
        self.send(|| self.request(Method::PUT, &path).json(&body)).await?;
        Ok(())
    }

    pub async fn represent_group(&self, group_id: &str, on: bool) -> ApiResult<()> {
        let path = format!("groups/{}/representation", utf8_percent_encode(group_id, URI_COMPONENT));
        let body = serde_json::json!({ "isRepresenting": on });
        self.send(|| self.request(Method::PUT, &path).json(&body)).await?;
        Ok(())
    }

    /// Joins an open group, or asks to join one that takes requests. Returns your
    /// membership status afterwards: `member` or `requested`.
    pub async fn join_group(&self, group_id: &str) -> ApiResult<String> {
        let path = format!("groups/{}/join", utf8_percent_encode(group_id, URI_COMPONENT));
        let v: serde_json::Value = decode(self.send(|| self.request(Method::POST, &path)).await?).await?;
        Ok(v.get("membershipStatus").and_then(|x| x.as_str()).unwrap_or("member").to_string())
    }

    pub async fn leave_group(&self, group_id: &str) -> ApiResult<()> {
        let path = format!("groups/{}/leave", utf8_percent_encode(group_id, URI_COMPONENT));
        self.send(|| self.request(Method::POST, &path)).await?;
        Ok(())
    }

    /// Takes back your request to join.
    pub async fn cancel_group_request(&self, group_id: &str) -> ApiResult<()> {
        let path = format!("groups/{}/requests", utf8_percent_encode(group_id, URI_COMPONENT));
        self.send(|| self.request(Method::DELETE, &path)).await?;
        Ok(())
    }
}

/// Pulls user IDs out of pasted text or a file: anything shaped like `usr_<uuid>`, in
/// order, without repeats. Works on CSV exports, one-per-line lists, or loose text.
pub fn user_ids_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find("usr_") {
        let tail = &rest[pos..];
        let len = tail.char_indices().find(|(i, c)| *i >= 4 && !(c.is_ascii_hexdigit() || *c == '-')).map(|(i, _)| i).unwrap_or(tail.len());
        let id = &tail[..len];
        if id.len() >= 40 && !out.iter().any(|x: &String| x == id) {
            out.push(id.to_string());
        }
        rest = &tail[len.max(4)..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiConfig;
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn finds_user_ids_in_text() {
        let a = "usr_c1644b5b-3ca4-45b4-97c6-a2a0de70d469";
        let b = "usr_12345678-90ab-cdef-1234-567890abcdef";
        let text = format!("name,id\nSomeone,{a}\n{b} spam {a}\nusr_short");
        assert_eq!(user_ids_in(&text), vec![a.to_string(), b.to_string()]);
    }

    #[tokio::test]
    async fn groups_members_posts_and_bans() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/users/usr_me/groups"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "groupId": "grp_1", "name": "Cabin Club", "shortCode": "CABIN", "discriminator": "1234", "memberCount": 42 }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/groups/grp_1/members"))
            .and(query_param("offset", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "userId": "usr_a", "joinedAt": "2026-01-01T00:00:00Z", "user": { "id": "usr_a", "displayName": "Ann" } },
                { "user": { "id": "usr_b" } },
                { "nothing": true }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/groups/grp_1/posts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "posts": [{ "title": "Movie night", "text": "Friday", "createdAt": "2026-11-01T20:00:00Z" }] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/groups/grp_1/bans"))
            .and(body_json(json!({ "userId": "usr_x" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/1/groups/grp_1/members/usr_me"))
            .and(body_json(json!({ "visibility": "friends" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        // Only the subscription that changed is sent.
        Mock::given(method("PUT"))
            .and(path("/api/1/groups/grp_1/members/usr_me"))
            .and(body_json(json!({ "isSubscribedToEventAnnouncements": false })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/1/groups/grp_1/bans/usr_x"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let api = ApiClient::new(ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() }).unwrap();
        let groups = api.my_groups("usr_me").await.unwrap();
        assert_eq!((groups[0].name.as_str(), groups[0].member_count), ("Cabin Club", 42));
        let members = api.group_members("grp_1", 0).await.unwrap();
        assert_eq!(members.len(), 2, "entries without a user are skipped");
        assert_eq!((members[0].display_name.as_str(), members[1].display_name.as_str()), ("Ann", "usr_b"));
        assert_eq!(api.group_posts("grp_1").await.unwrap()[0].title, "Movie night");
        api.ban_from_group("grp_1", "usr_x").await.unwrap();
        api.unban_from_group("grp_1", "usr_x").await.unwrap();
        api.set_membership_visibility("grp_1", "usr_me", "friends").await.unwrap();
        api.set_group_subscriptions("grp_1", "usr_me", None, Some(false)).await.unwrap();
    }

    #[test]
    fn only_public_memberships_can_be_represented() {
        let g: MyGroup = serde_json::from_str(r#"{"groupId":"grp_1","memberVisibility":"friends"}"#).unwrap();
        assert!(!g.can_represent());
        let g: MyGroup = serde_json::from_str(r#"{"groupId":"grp_1","memberVisibility":"visible"}"#).unwrap();
        assert!(g.can_represent());
        assert!(!MyGroup { member_visibility: "hidden".into(), ..Default::default() }.can_represent());
    }
}
