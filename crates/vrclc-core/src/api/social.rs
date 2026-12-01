//! Social actions: status, invites, search, instances and notifications.
//! Endpoints follow the community API documentation.

use percent_encoding::utf8_percent_encode;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiResult, CurrentUser, LOCATION, LimitedUser, URI_COMPONENT, decode};
use crate::pipeline::Notification;

/// A VRChat status a user can pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// "Join Me": anyone can join without asking.
    #[serde(rename = "join me")]
    JoinMe,
    /// "Online".
    Active,
    /// "Ask Me": friends have to request an invite.
    #[serde(rename = "ask me")]
    AskMe,
    /// "Do Not Disturb".
    Busy,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::JoinMe, Status::Active, Status::AskMe, Status::Busy];

    /// The word the API uses.
    pub fn api_name(self) -> &'static str {
        match self {
            Status::JoinMe => "join me",
            Status::Active => "active",
            Status::AskMe => "ask me",
            Status::Busy => "busy",
        }
    }

    /// The label VRChat shows.
    pub fn label(self) -> &'static str {
        match self {
            Status::JoinMe => "Join Me",
            Status::Active => "Online",
            Status::AskMe => "Ask Me",
            Status::Busy => "Do Not Disturb",
        }
    }

    pub fn from_api(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|st| st.api_name() == s)
    }
}

/// A world as search results list it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LimitedWorld {
    pub id: String,
    pub name: String,
    /// `public` or `private`.
    pub release_status: String,
    pub author_name: String,
    pub capacity: u32,
    pub occupants: u32,
    pub favorites: u64,
    pub thumbnail_image_url: String,
    pub tags: Vec<String>,
}

impl LimitedWorld {
    /// True while the world is in Community Labs (uploaded but not yet published).
    pub fn is_labs(&self) -> bool {
        self.tags.iter().any(|t| t == LABS_TAG)
    }
}

/// The tag VRChat puts on Community Labs worlds.
const LABS_TAG: &str = "system_labs";

/// Which side of Community Labs a world search looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabsFilter {
    Exclude,
    Only,
}

/// A live instance of a world.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstanceInfo {
    pub id: String,
    pub location: String,
    pub world_id: String,
    #[serde(rename = "n_users")]
    pub user_count: u32,
    pub capacity: u32,
    pub region: String,
    pub full: bool,
    /// For group instances: the group's name, when VRChat includes it.
    #[serde(default, deserialize_with = "group_name")]
    #[serde(rename = "group")]
    pub group_name: String,
    #[serde(default, rename = "ageGate")]
    pub age_gate: bool,
}

/// Reads `group.name` from an instance.
fn group_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v: serde_json::Value = serde::Deserialize::deserialize(d)?;
    Ok(v.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string())
}

/// Who can join a new instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewInstanceAccess {
    Public,
    FriendsPlus,
    Friends,
    InvitePlus,
    Invite,
}

impl NewInstanceAccess {
    pub const ALL: [NewInstanceAccess; 5] = [Self::Public, Self::FriendsPlus, Self::Friends, Self::InvitePlus, Self::Invite];

    pub fn label(self) -> &'static str {
        match self {
            Self::Public => "Public",
            Self::FriendsPlus => "Friends+",
            Self::Friends => "Friends",
            Self::InvitePlus => "Invite+",
            Self::Invite => "Invite",
        }
    }
}

/// Which list of saved messages: the ones sent with invites, or with invite requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Invite,
    Request,
}

impl MessageKind {
    fn api_name(self) -> &'static str {
        match self {
            MessageKind::Invite => "message",
            MessageKind::Request => "request",
        }
    }
}

/// One saved message slot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedMessage {
    pub slot: u32,
    pub message: String,
    /// VRChat only lets a slot be changed about once an hour.
    pub can_be_updated: bool,
    pub remaining_cooldown_minutes: u32,
}

/// VRChat's server regions.
pub const REGIONS: [(&str, &str); 4] = [("us", "US West"), ("use", "US East"), ("eu", "Europe"), ("jp", "Japan")];

impl ApiClient {
    /// Sets the signed-in user's status and status message.
    pub async fn set_status(&self, user_id: &str, status: Status, description: &str) -> ApiResult<CurrentUser> {
        let path = format!("users/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        let body = serde_json::json!({ "status": status.api_name(), "statusDescription": description });
        decode(self.send(|| self.request(Method::PUT, &path).json(&body)).await?).await
    }

    /// Sends yourself an invite to an instance (`wrld_…:…`); accepting it in game takes
    /// you there. The way to "join" from outside the game while it's running.
    pub async fn invite_myself(&self, location: &str) -> ApiResult<()> {
        let path = format!("invite/myself/to/{}", utf8_percent_encode(location, LOCATION));
        self.send(|| self.request(Method::POST, &path)).await?;
        Ok(())
    }

    /// Invites a friend to an instance, optionally with one of your saved messages.
    pub async fn invite_user(&self, user_id: &str, location: &str, message_slot: Option<u32>) -> ApiResult<()> {
        let path = format!("invite/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        let mut body = serde_json::json!({ "instanceId": location });
        if let Some(slot) = message_slot {
            body["messageSlot"] = slot.into();
        }
        self.send(|| self.request(Method::POST, &path).json(&body)).await?;
        Ok(())
    }

    /// Asks a friend to invite you to where they are, optionally with a saved message.
    pub async fn request_invite(&self, user_id: &str, message_slot: Option<u32>) -> ApiResult<()> {
        let path = format!("requestInvite/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        let body = match message_slot {
            Some(slot) => serde_json::json!({ "messageSlot": slot }),
            None => serde_json::json!({}),
        };
        self.send(|| self.request(Method::POST, &path).json(&body)).await?;
        Ok(())
    }

    /// Your saved messages of one kind, by slot.
    pub async fn saved_messages(&self, my_id: &str, kind: MessageKind) -> ApiResult<Vec<SavedMessage>> {
        let path = format!("message/{}/{}", utf8_percent_encode(my_id, URI_COMPONENT), kind.api_name());
        let mut list: Vec<SavedMessage> = decode(self.send(|| self.request(Method::GET, &path)).await?).await?;
        list.sort_by_key(|m| m.slot);
        Ok(list)
    }

    /// Changes one saved message. Returns the updated list.
    pub async fn set_saved_message(&self, my_id: &str, kind: MessageKind, slot: u32, text: &str) -> ApiResult<Vec<SavedMessage>> {
        let path = format!("message/{}/{}/{slot}", utf8_percent_encode(my_id, URI_COMPONENT), kind.api_name());
        let body = serde_json::json!({ "message": text });
        let mut list: Vec<SavedMessage> = decode(self.send(|| self.request(Method::PUT, &path).json(&body)).await?).await?;
        list.sort_by_key(|m| m.slot);
        Ok(list)
    }

    /// Searches users by name. One page of up to `n` results.
    pub async fn search_users(&self, query: &str, n: usize) -> ApiResult<Vec<LimitedUser>> {
        let q = [("search", query.to_string()), ("n", n.min(100).to_string())];
        decode(self.send(|| self.request(Method::GET, "users").query(&q)).await?).await
    }

    /// Searches worlds by name, best matches first. One page of up to `n` results.
    ///
    /// VRChat sorts by popularity unless told otherwise, which buries quieter worlds
    /// below the first page even when the name matches exactly.
    pub async fn search_worlds(&self, query: &str, n: usize, labs: LabsFilter) -> ApiResult<Vec<LimitedWorld>> {
        let labs_param = match labs {
            LabsFilter::Exclude => "notag",
            LabsFilter::Only => "tag",
        };
        let q = [
            ("search", query.to_string()),
            ("sort", "relevance".to_string()),
            (labs_param, LABS_TAG.to_string()),
            ("n", n.min(100).to_string()),
        ];
        decode(self.send(|| self.request(Method::GET, "worlds").query(&q)).await?).await
    }

    /// Your own uploaded worlds, public and private. World search only finds public ones.
    pub async fn my_worlds(&self) -> ApiResult<Vec<LimitedWorld>> {
        let mut all = Vec::new();
        loop {
            let q = [("user", "me".to_string()), ("releaseStatus", "all".to_string()), ("n", "100".to_string()), ("offset", all.len().to_string())];
            let page: Vec<LimitedWorld> = decode(self.send(|| self.request(Method::GET, "worlds").query(&q)).await?).await?;
            let done = page.len() < 100;
            all.extend(page);
            if done || all.len() >= 1000 {
                return Ok(all);
            }
        }
    }

    /// Details of a live instance (`wrld_…:…`), such as how many people are in it.
    pub async fn instance(&self, location: &str) -> ApiResult<InstanceInfo> {
        let path = format!("instances/{}", utf8_percent_encode(location, LOCATION));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    /// Starts a new instance of a world and returns it; its `location` is what to join.
    pub async fn create_instance(&self, world_id: &str, access: NewInstanceAccess, region: &str, owner_id: &str) -> ApiResult<InstanceInfo> {
        let (kind, can_request) = match access {
            NewInstanceAccess::Public => ("public", false),
            NewInstanceAccess::FriendsPlus => ("hidden", false),
            NewInstanceAccess::Friends => ("friends", false),
            NewInstanceAccess::InvitePlus => ("private", true),
            NewInstanceAccess::Invite => ("private", false),
        };
        let mut body = serde_json::json!({ "worldId": world_id, "type": kind, "region": region });
        if access != NewInstanceAccess::Public {
            body["ownerId"] = owner_id.into();
            body["canRequestInvite"] = can_request.into();
        }
        decode(self.send(|| self.request(Method::POST, "instances").json(&body)).await?).await
    }

    /// Pending notifications (invites, friend requests…).
    pub async fn notifications(&self) -> ApiResult<Vec<Notification>> {
        let q = [("n", "100")];
        decode(self.send(|| self.request(Method::GET, "auth/user/notifications").query(&q)).await?).await
    }

    /// VRChat's newer notifications (group invites, announcements, events…), read into
    /// the same shape as the older ones.
    pub async fn notifications_v2(&self) -> ApiResult<Vec<Notification>> {
        let q = [("limit", "100")];
        let list: Vec<serde_json::Value> = decode(self.send(|| self.request(Method::GET, "notifications").query(&q)).await?).await?;
        Ok(list.iter().filter_map(Notification::from_v2).collect())
    }

    /// Both kinds of notifications, newest first. The newer list failing (it is newer and
    /// less documented) doesn't hide the older one.
    pub async fn all_notifications(&self) -> ApiResult<Vec<Notification>> {
        let mut list = self.notifications().await?;
        match self.notifications_v2().await {
            Ok(v2) => list.extend(v2),
            Err(e) => crate::applog::warn(&format!("newer notifications: {e}")),
        }
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(list)
    }

    /// Answers a newer notification with one of the responses it offers.
    pub async fn respond_notification_v2(&self, notification_id: &str, response_type: &str, data: &str) -> ApiResult<()> {
        let path = format!("notifications/{}/respond", utf8_percent_encode(notification_id, URI_COMPONENT));
        let body = serde_json::json!({ "responseType": response_type, "responseData": data });
        self.send(|| self.request(Method::POST, &path).json(&body)).await?;
        Ok(())
    }

    /// Deletes a newer notification.
    pub async fn delete_notification_v2(&self, notification_id: &str) -> ApiResult<()> {
        let path = format!("notifications/{}", utf8_percent_encode(notification_id, URI_COMPONENT));
        self.send(|| self.request(Method::DELETE, &path)).await?;
        Ok(())
    }

    /// Accepts a friend request notification.
    pub async fn accept_friend_request(&self, notification_id: &str) -> ApiResult<()> {
        let path = format!("auth/user/notifications/{}/accept", utf8_percent_encode(notification_id, URI_COMPONENT));
        self.send(|| self.request(Method::PUT, &path)).await?;
        Ok(())
    }

    /// Dismisses a notification without acting on it.
    pub async fn hide_notification(&self, notification_id: &str) -> ApiResult<()> {
        let path = format!("auth/user/notifications/{}/hide", utf8_percent_encode(notification_id, URI_COMPONENT));
        self.send(|| self.request(Method::PUT, &path)).await?;
        Ok(())
    }

    /// Sends a friend request.
    pub async fn send_friend_request(&self, user_id: &str) -> ApiResult<()> {
        let path = format!("user/{}/friendRequest", utf8_percent_encode(user_id, URI_COMPONENT));
        self.send(|| self.request(Method::POST, &path)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ApiConfig, ApiError};
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn client(server: &MockServer) -> ApiClient {
        ApiClient::new(ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() }).unwrap()
    }

    #[tokio::test]
    async fn status_invites_and_search() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/api/1/users/usr_me"))
            .and(body_json(json!({ "status": "ask me", "statusDescription": "editing" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "status": "ask me", "statusDescription": "editing" })))
            .mount(&server)
            .await;
        // VRChat rejects an encoded ":" in locations, so it must arrive as is.
        Mock::given(method("POST"))
            .and(path("/api/1/invite/myself/to/wrld_a:1~region(eu)"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/invite/usr_f"))
            .and(body_json(json!({ "instanceId": "wrld_a:1" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds"))
            .and(query_param("user", "me"))
            .and(query_param("releaseStatus", "all"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_mine", "name": "Secret Build", "releaseStatus": "private" }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds"))
            .and(query_param("search", "cozy cabin"))
            .and(query_param("sort", "relevance"))
            .and(query_param("notag", "system_labs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_c", "name": "Cozy Cabin", "occupants": 12 }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds"))
            .and(query_param("search", "cozy cabin"))
            .and(query_param("tag", "system_labs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_l", "name": "Cozy Labs", "tags": ["system_labs"] }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/instances/wrld_a:1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1", "n_users": 7, "capacity": 32, "region": "eu" })))
            .mount(&server)
            .await;

        let api = client(&server).await;
        let me = api.set_status("usr_me", Status::AskMe, "editing").await.unwrap();
        assert_eq!(Status::from_api(&me.status), Some(Status::AskMe));
        api.invite_myself("wrld_a:1~region(eu)").await.unwrap();
        api.invite_user("usr_f", "wrld_a:1", None).await.unwrap();
        let worlds = api.search_worlds("cozy cabin", 20, LabsFilter::Exclude).await.unwrap();
        let labs = api.search_worlds("cozy cabin", 20, LabsFilter::Only).await.unwrap();
        assert!(labs[0].is_labs() && !worlds[0].is_labs());
        let mine = api.my_worlds().await.unwrap();
        assert_eq!((mine[0].name.as_str(), mine[0].release_status.as_str()), ("Secret Build", "private"));
        assert_eq!((worlds[0].name.as_str(), worlds[0].occupants), ("Cozy Cabin", 12));
        let inst = api.instance("wrld_a:1").await.unwrap();
        assert_eq!((inst.user_count, inst.capacity), (7, 32));
    }

    #[tokio::test]
    async fn world_instances_and_new_instance() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/worlds/wrld_c"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wrld_c", "name": "Cozy Cabin", "capacity": 16, "instances": [["123~region(eu)", 5], ["77", 1]]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/instances"))
            .and(body_json(json!({ "worldId": "wrld_c", "type": "private", "region": "eu", "ownerId": "usr_me", "canRequestInvite": true })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "wrld_c:999~private(usr_me)~canRequestInvite~region(eu)",
                "location": "wrld_c:999~private(usr_me)~canRequestInvite~region(eu)", "n_users": 0, "capacity": 16
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/instances"))
            .and(body_json(json!({ "worldId": "wrld_c", "type": "public", "region": "us" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "location": "wrld_c:1000~region(us)" })))
            .mount(&server)
            .await;

        let api = client(&server).await;
        let w = api.world("wrld_c").await.unwrap();
        assert_eq!(w.instances, vec![("123~region(eu)".to_string(), 5), ("77".to_string(), 1)]);
        let inst = api.create_instance("wrld_c", NewInstanceAccess::InvitePlus, "eu", "usr_me").await.unwrap();
        assert_eq!(crate::Location::parse(&inst.location).unwrap().access, crate::Access::InvitePlus);
        let public = api.create_instance("wrld_c", NewInstanceAccess::Public, "us", "usr_me").await.unwrap();
        assert_eq!(public.location, "wrld_c:1000~region(us)");
    }

    #[tokio::test]
    async fn saved_messages() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/message/usr_me/message"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "slot": 1, "message": "Come see this", "canBeUpdated": false, "remainingCooldownMinutes": 42 },
                { "slot": 0, "message": "Hey, join me!", "canBeUpdated": true }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/1/message/usr_me/request/3"))
            .and(body_json(json!({ "message": "Can I come?" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "slot": 3, "message": "Can I come?" }])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/invite/usr_f"))
            .and(body_json(json!({ "instanceId": "wrld_a:1", "messageSlot": 0 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/1/requestInvite/usr_f"))
            .and(body_json(json!({ "messageSlot": 3 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let api = client(&server).await;
        let list = api.saved_messages("usr_me", MessageKind::Invite).await.unwrap();
        assert_eq!(list.iter().map(|m| m.slot).collect::<Vec<_>>(), [0, 1], "sorted by slot");
        assert_eq!(list[1].remaining_cooldown_minutes, 42);
        let updated = api.set_saved_message("usr_me", MessageKind::Request, 3, "Can I come?").await.unwrap();
        assert_eq!(updated[0].message, "Can I come?");
        api.invite_user("usr_f", "wrld_a:1", Some(0)).await.unwrap();
        api.request_invite("usr_f", Some(3)).await.unwrap();
    }

    #[tokio::test]
    async fn notifications_accept_and_hide() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/auth/user/notifications"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "not_1", "type": "friendRequest", "senderUserId": "usr_x", "senderUsername": "X", "created_at": "2026-11-05T01:00:00Z" }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/1/auth/user/notifications/not_1/accept"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": { "message": "ok" } })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/1/auth/user/notifications/not_2/hide"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": { "message": "Notification not found" } })))
            .mount(&server)
            .await;

        let api = client(&server).await;
        let list = api.notifications().await.unwrap();
        assert_eq!((list[0].kind.as_str(), list[0].sender_username.as_str()), ("friendRequest", "X"));
        api.accept_friend_request("not_1").await.unwrap();
        assert!(matches!(api.hide_notification("not_2").await, Err(ApiError::Http { status: 404, message }) if message == "Notification not found"));
    }
}
