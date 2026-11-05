//! Social actions: status, invites, search, instances and notifications.
//! Endpoints follow the community API documentation.

use percent_encoding::utf8_percent_encode;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiResult, CurrentUser, LimitedUser, URI_COMPONENT, decode};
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
    pub author_name: String,
    pub capacity: u32,
    pub occupants: u32,
    pub favorites: u64,
    pub thumbnail_image_url: String,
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
}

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
        let path = format!("invite/myself/to/{}", utf8_percent_encode(location, URI_COMPONENT));
        self.send(|| self.request(Method::POST, &path)).await?;
        Ok(())
    }

    /// Invites a friend to an instance.
    pub async fn invite_user(&self, user_id: &str, location: &str) -> ApiResult<()> {
        let path = format!("invite/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        let body = serde_json::json!({ "instanceId": location });
        self.send(|| self.request(Method::POST, &path).json(&body)).await?;
        Ok(())
    }

    /// Asks a friend to invite you to where they are.
    pub async fn request_invite(&self, user_id: &str) -> ApiResult<()> {
        let path = format!("requestInvite/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        self.send(|| self.request(Method::POST, &path).json(&serde_json::json!({}))).await?;
        Ok(())
    }

    /// Searches users by name. One page of up to `n` results.
    pub async fn search_users(&self, query: &str, n: usize) -> ApiResult<Vec<LimitedUser>> {
        let q = [("search", query.to_string()), ("n", n.min(100).to_string())];
        decode(self.send(|| self.request(Method::GET, "users").query(&q)).await?).await
    }

    /// Searches worlds by name. One page of up to `n` results.
    pub async fn search_worlds(&self, query: &str, n: usize) -> ApiResult<Vec<LimitedWorld>> {
        let q = [("search", query.to_string()), ("n", n.min(100).to_string())];
        decode(self.send(|| self.request(Method::GET, "worlds").query(&q)).await?).await
    }

    /// Details of a live instance (`wrld_…:…`), such as how many people are in it.
    pub async fn instance(&self, location: &str) -> ApiResult<InstanceInfo> {
        let path = format!("instances/{}", utf8_percent_encode(location, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    /// Pending notifications (invites, friend requests…).
    pub async fn notifications(&self) -> ApiResult<Vec<Notification>> {
        let q = [("n", "100")];
        decode(self.send(|| self.request(Method::GET, "auth/user/notifications").query(&q)).await?).await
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
        // The location's ":" and "~" must reach the server intact enough to route.
        Mock::given(method("POST"))
            .and(path("/api/1/invite/myself/to/wrld_a%3A1~region(eu)"))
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
            .and(query_param("search", "cozy cabin"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_c", "name": "Cozy Cabin", "occupants": 12 }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/instances/wrld_a%3A1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1", "n_users": 7, "capacity": 32, "region": "eu" })))
            .mount(&server)
            .await;

        let api = client(&server).await;
        let me = api.set_status("usr_me", Status::AskMe, "editing").await.unwrap();
        assert_eq!(Status::from_api(&me.status), Some(Status::AskMe));
        api.invite_myself("wrld_a:1~region(eu)").await.unwrap();
        api.invite_user("usr_f", "wrld_a:1").await.unwrap();
        let worlds = api.search_worlds("cozy cabin", 20).await.unwrap();
        assert_eq!((worlds[0].name.as_str(), worlds[0].occupants), ("Cozy Cabin", 12));
        let inst = api.instance("wrld_a:1").await.unwrap();
        assert_eq!((inst.user_count, inst.capacity), (7, 32));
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
