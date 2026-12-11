//! Running a group you have rights in (UI-DET-GROUP-ADMIN-01): its info and pictures,
//! the announcement, posts, calendar events, roles, join requests and members.
//! Endpoints follow the community API documentation; the parts VRC-LC hasn't seen
//! answered live are read leniently.

use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::groups::member_from;
use super::details::enc;
use super::{ApiClient, ApiError, ApiResult, GroupMember, decode};

/// Every group permission VRChat lists, with words for it, in the order VRC-LC shows them.
pub const GROUP_PERMISSIONS: &[(&str, &str)] = &[
    ("group-data-manage", "Change group info and pictures"),
    ("group-announcement-manage", "Post announcements and posts"),
    ("group-calendar-manage", "Manage events"),
    ("group-galleries-manage", "Manage galleries"),
    ("group-roles-manage", "Create and change roles"),
    ("group-roles-assign", "Give and take roles"),
    ("group-default-role-manage", "Change the default role"),
    ("group-members-manage", "Manage members and join requests"),
    ("group-members-remove", "Kick members"),
    ("group-members-viewall", "See all members"),
    ("group-bans-manage", "Ban and unban"),
    ("group-invites-manage", "Invite people"),
    ("group-audit-view", "See the audit log"),
    ("group-instance-join", "Join group instances"),
    ("group-instance-open-create", "Open group-public instances"),
    ("group-instance-plus-create", "Open group+ instances"),
    ("group-instance-public-create", "Open public instances"),
    ("group-instance-restricted-create", "Open role-restricted instances"),
    ("group-instance-age-gated-create", "Open age-gated instances"),
    ("group-instance-manage", "Manage group instances"),
    ("group-instance-moderate", "Moderate group instances"),
    ("group-instance-announcement-create", "Send instance announcements"),
    ("group-instance-calendar-link", "Link instances to events"),
    ("group-instance-queue-priority", "Queue priority"),
    ("group-instance-bypass-avatar-performance", "Bypass avatar performance limits"),
    ("group-instance-plus-portal", "Drop group+ portals"),
    ("group-instance-plus-portal-unlocked", "Drop unlocked group+ portals"),
];

/// Event categories VRChat accepts, with words for them.
pub const EVENT_CATEGORIES: &[(&str, &str)] = &[
    ("hangout", "Hangout"),
    ("music", "Music"),
    ("dance", "Dance"),
    ("performance", "Performance"),
    ("gaming", "Gaming"),
    ("roleplaying", "Roleplaying"),
    ("exploration", "Exploration"),
    ("education", "Education"),
    ("arts", "Arts"),
    ("avatars", "Avatars"),
    ("film_media", "Film & media"),
    ("wellness", "Wellness"),
    ("other", "Other"),
];

/// Whether a permission list (yours in a group, from `myMember.permissions`) allows `what`.
pub fn has_permission(permissions: &[String], what: &str) -> bool {
    permissions.iter().any(|p| p == "*" || p == what)
}

/// An event on a group's calendar.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupEvent {
    pub id: String,
    pub title: String,
    pub description: String,
    /// ISO times.
    pub starts_at: String,
    pub ends_at: String,
    pub category: String,
    /// `group` or `public`.
    pub access_type: String,
    pub image_url: String,
    pub interested_user_count: u32,
    pub is_draft: bool,
}

impl ApiClient {
    async fn group_write(&self, method: Method, path: &str, body: Option<&serde_json::Value>) -> ApiResult<serde_json::Value> {
        let resp = self
            .send(|| {
                let r = self.request(method.clone(), path);
                match body {
                    Some(b) => r.json(b),
                    None => r,
                }
            })
            .await?;
        let bytes = resp.bytes().await.map_err(ApiError::Network)?;
        Ok(serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    /// Changes a group's name, description, rules, links, languages, join state, or
    /// pictures (`iconId`, `bannerId`). Only the fields given change.
    pub async fn update_group(&self, group_id: &str, changes: &serde_json::Value) -> ApiResult<()> {
        self.group_write(Method::PUT, &format!("groups/{}", enc(group_id)), Some(changes)).await.map(|_| ())
    }

    /// Uploads a PNG and returns its file ID. `tag` says what it's for (`icon`, `gallery`…).
    pub async fn upload_image(&self, png: Vec<u8>, tag: &str) -> ApiResult<String> {
        let resp = self
            .send(|| {
                let part = reqwest::multipart::Part::bytes(png.clone()).file_name("image.png").mime_str("image/png").expect("a valid MIME type");
                let form = reqwest::multipart::Form::new().text("tag", tag.to_string()).part("file", part);
                self.request(Method::POST, "file/image").multipart(form)
            })
            .await?;
        let v: serde_json::Value = decode(resp).await?;
        v.get("id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| ApiError::Decode("the upload didn't return a file ID".into()))
    }

    /// Replaces the group's announcement (VRChat keeps only one).
    pub async fn create_group_announcement(&self, group_id: &str, title: &str, text: &str, notify: bool) -> ApiResult<()> {
        let body = serde_json::json!({ "title": title, "text": text, "sendNotification": notify });
        self.group_write(Method::POST, &format!("groups/{}/announcement", enc(group_id)), Some(&body)).await.map(|_| ())
    }

    pub async fn delete_group_announcement(&self, group_id: &str) -> ApiResult<()> {
        self.group_write(Method::DELETE, &format!("groups/{}/announcement", enc(group_id)), None).await.map(|_| ())
    }

    /// `visibility` is `group` (members only) or `public`.
    pub async fn create_group_post(&self, group_id: &str, title: &str, text: &str, visibility: &str, notify: bool) -> ApiResult<()> {
        let body = serde_json::json!({ "title": title, "text": text, "visibility": visibility, "sendNotification": notify });
        self.group_write(Method::POST, &format!("groups/{}/posts", enc(group_id)), Some(&body)).await.map(|_| ())
    }

    pub async fn delete_group_post(&self, group_id: &str, post_id: &str) -> ApiResult<()> {
        self.group_write(Method::DELETE, &format!("groups/{}/posts/{}", enc(group_id), enc(post_id)), None).await.map(|_| ())
    }

    /// Upcoming and recent events. The answer is `{"results": [...]}` or a bare list.
    pub async fn group_events(&self, group_id: &str) -> ApiResult<Vec<GroupEvent>> {
        let v = self.get_json(&format!("calendar/{}", enc(group_id)), &[("n", "50".into())]).await?;
        let list = v.get("results").unwrap_or(&v).as_array().cloned().unwrap_or_default();
        let mut events: Vec<GroupEvent> = list.into_iter().filter_map(|e| serde_json::from_value(e).ok()).filter(|e: &GroupEvent| !e.id.is_empty()).collect();
        events.sort_by(|a, b| a.starts_at.cmp(&b.starts_at));
        Ok(events)
    }

    /// `event` is the create-event body: title, description, startsAt, endsAt, category,
    /// accessType, sendCreationNotification…
    pub async fn create_group_event(&self, group_id: &str, event: &serde_json::Value) -> ApiResult<()> {
        self.group_write(Method::POST, &format!("calendar/{}/event", enc(group_id)), Some(event)).await.map(|_| ())
    }

    pub async fn delete_group_event(&self, group_id: &str, event_id: &str) -> ApiResult<()> {
        self.group_write(Method::DELETE, &format!("calendar/{}/{}", enc(group_id), enc(event_id)), None).await.map(|_| ())
    }

    /// Creates a role (`role_id` empty) or changes one. `role` holds name, description,
    /// permissions, isSelfAssignable, isAddedOnJoin, requiresTwoFactor.
    pub async fn save_group_role(&self, group_id: &str, role_id: &str, role: &serde_json::Value) -> ApiResult<()> {
        if role_id.is_empty() {
            self.group_write(Method::POST, &format!("groups/{}/roles", enc(group_id)), Some(role)).await.map(|_| ())
        } else {
            self.group_write(Method::PUT, &format!("groups/{}/roles/{}", enc(group_id), enc(role_id)), Some(role)).await.map(|_| ())
        }
    }

    pub async fn delete_group_role(&self, group_id: &str, role_id: &str) -> ApiResult<()> {
        self.group_write(Method::DELETE, &format!("groups/{}/roles/{}", enc(group_id), enc(role_id)), None).await.map(|_| ())
    }

    /// The role IDs one member has.
    pub async fn group_member_roles(&self, group_id: &str, user_id: &str) -> ApiResult<Vec<String>> {
        let v = self.get_json(&format!("groups/{}/members/{}", enc(group_id), enc(user_id)), &[]).await?;
        Ok(v.get("roleIds").and_then(|r| r.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default())
    }

    pub async fn set_group_member_role(&self, group_id: &str, user_id: &str, role_id: &str, on: bool) -> ApiResult<()> {
        let path = format!("groups/{}/members/{}/roles/{}", enc(group_id), enc(user_id), enc(role_id));
        self.group_write(if on { Method::PUT } else { Method::DELETE }, &path, None).await.map(|_| ())
    }

    pub async fn kick_group_member(&self, group_id: &str, user_id: &str) -> ApiResult<()> {
        self.group_write(Method::DELETE, &format!("groups/{}/members/{}", enc(group_id), enc(user_id)), None).await.map(|_| ())
    }

    /// People asking to join. Fails without the right to manage members.
    pub async fn group_join_requests(&self, group_id: &str) -> ApiResult<Vec<GroupMember>> {
        let v = self.get_json(&format!("groups/{}/requests", enc(group_id)), &[("n", "100".into())]).await?;
        Ok(v.as_array().map(|a| a.iter().filter_map(member_from).collect()).unwrap_or_default())
    }

    /// Accepts or rejects a join request; `block` stops them asking again.
    pub async fn answer_group_join_request(&self, group_id: &str, user_id: &str, accept: bool, block: bool) -> ApiResult<()> {
        let body = serde_json::json!({ "action": if accept { "accept" } else { "reject" }, "block": block });
        self.group_write(Method::PUT, &format!("groups/{}/requests/{}", enc(group_id), enc(user_id)), Some(&body)).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::GroupRole;

    #[test]
    fn owner_star_allows_everything() {
        let mine = vec!["*".to_string()];
        assert!(has_permission(&mine, "group-roles-manage"));
        let some = vec!["group-announcement-manage".to_string()];
        assert!(has_permission(&some, "group-announcement-manage"));
        assert!(!has_permission(&some, "group-data-manage"));
        assert!(!has_permission(&[], "group-data-manage"));
    }

    #[test]
    fn events_read_leniently() {
        let e: GroupEvent = serde_json::from_str(r#"{"id":"cal_1","title":"Meetup","startsAt":"2026-12-12T20:00:00Z","endsAt":"2026-12-12T22:00:00Z","category":"hangout","accessType":"group","extra":1}"#).unwrap();
        assert_eq!(e.title, "Meetup");
        assert_eq!(e.access_type, "group");
    }

    #[test]
    fn roles_read_permissions() {
        let r: GroupRole = serde_json::from_str(r#"{"id":"grol_1","name":"Mod","permissions":["group-bans-manage"],"order":2,"isManagementRole":false}"#).unwrap();
        assert_eq!(r.permissions, vec!["group-bans-manage"]);
        assert_eq!(r.order, 2);
    }
}
