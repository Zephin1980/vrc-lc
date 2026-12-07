//! VRChat's real-time event stream ("pipeline"), a websocket at
//! `wss://pipeline.vrchat.cloud/?authToken=<auth cookie>`.
//!
//! Each message is `{"type": "...", "content": "<JSON as a string>"}`. The types handled
//! here follow the community API documentation; anything else arrives as
//! [`PipelineEvent::Other`] so nothing is silently lost.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::api::LimitedUser;

pub const DEFAULT_PIPELINE_URL: &str = "wss://pipeline.vrchat.cloud/";

/// A notification such as an invite or friend request.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Notification {
    pub id: String,
    /// `invite`, `requestInvite`, `friendRequest`, `inviteResponse`, …
    #[serde(rename = "type")]
    pub kind: String,
    pub sender_user_id: String,
    pub sender_username: String,
    pub message: String,
    /// Extra data; for invites this includes `worldId` and `worldName`.
    pub details: serde_json::Value,
    #[serde(rename = "created_at")]
    pub created_at: String,
}

impl Notification {
    /// True for VRChat's newer notifications (group invites, announcements, events…),
    /// whose kinds have dots: `group.invite`.
    pub fn is_v2(&self) -> bool {
        self.kind.contains('.')
    }

    /// Reads one of VRChat's newer notifications (`GET /notifications`, or a
    /// `notification-v2` event) into the same shape. `details` keeps the whole object, so
    /// its `data` (group IDs, names) and `responses` (what can be answered) stay available.
    pub fn from_v2(v: &serde_json::Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let id = s("id");
        if id.is_empty() {
            return None;
        }
        let data = v.get("data");
        let d = |k: &str| data.and_then(|x| x.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let title = s("title");
        let message = s("message");
        let text = match (title.is_empty(), message.is_empty()) {
            (false, false) if title != message => format!("{title}: {message}"),
            (false, _) => title,
            _ => message,
        };
        let sender = [s("senderUsername"), d("managerUserDisplayName"), d("ownerName"), d("groupName")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
        Some(Self {
            id,
            kind: s("type"),
            sender_user_id: s("senderUserId"),
            sender_username: sender,
            message: text,
            details: v.clone(),
            created_at: s("createdAt"),
        })
    }

    /// The group a newer notification is about, from its data or its link.
    pub fn group(&self) -> Option<(String, String)> {
        let data = self.details.get("data");
        let d = |k: &str| data.and_then(|x| x.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let link = self.details.get("link").and_then(|x| x.as_str()).unwrap_or("");
        let from_link = link.split([':', ',']).find(|p| p.starts_with("grp_")).unwrap_or("").to_string();
        let id = [d("groupId"), d("ownerId"), from_link].into_iter().find(|x| x.starts_with("grp_"))?;
        let name = [d("groupName"), d("ownerName")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
        Some((id, name))
    }

    /// The answers VRChat offers for a newer notification: (`accept`, data), …
    pub fn responses(&self) -> Vec<(String, String)> {
        self.details
            .get("responses")
            .and_then(|r| r.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|r| Some((r.get("type")?.as_str()?.to_string(), r.get("data").and_then(|d| d.as_str()).unwrap_or("").to_string())))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PipelineEvent {
    /// Connected (or reconnected); a good moment to refresh the friends list.
    Connected,
    /// The connection dropped; it's retried after a pause.
    Disconnected { reason: String },
    FriendOnline { user_id: String, user: Option<LimitedUser>, location: String },
    /// Online on the website or app, not in the game.
    FriendActive { user_id: String, user: Option<LimitedUser> },
    FriendOffline { user_id: String },
    FriendLocation { user_id: String, user: Option<LimitedUser>, location: String, traveling_to: String },
    /// Profile, status or avatar changed.
    FriendUpdate { user_id: String, user: Option<LimitedUser> },
    FriendAdded { user_id: String, user: Option<LimitedUser> },
    FriendRemoved { user_id: String },
    Notification(Notification),
    /// The signed-in user's own profile changed.
    UserUpdate,
    /// You joined or left a group, or your membership changed ("group-joined",
    /// "group-left", "group-member-updated", ...): reload your groups.
    GroupsChanged { kind: String },
    Other { kind: String, content: String },
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    content: serde_json::Value,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct FriendContent {
    user_id: String,
    user: Option<LimitedUser>,
    location: String,
    traveling_to_location: String,
}

/// Turns one websocket text message into an event.
pub fn parse_message(text: &str) -> Option<PipelineEvent> {
    let env: Envelope = serde_json::from_str(text).ok()?;
    // `content` is usually JSON encoded as a string, occasionally a plain object.
    let content = match &env.content {
        serde_json::Value::String(s) => serde_json::from_str(s).unwrap_or(serde_json::Value::String(s.clone())),
        other => other.clone(),
    };
    let friend = || serde_json::from_value::<FriendContent>(content.clone()).unwrap_or_default();
    Some(match env.kind.as_str() {
        "friend-online" => {
            let f = friend();
            PipelineEvent::FriendOnline { user_id: f.user_id, user: f.user, location: f.location }
        }
        "friend-active" => {
            let f = friend();
            PipelineEvent::FriendActive { user_id: f.user_id, user: f.user }
        }
        "friend-offline" => PipelineEvent::FriendOffline { user_id: friend().user_id },
        "friend-location" => {
            let f = friend();
            PipelineEvent::FriendLocation { user_id: f.user_id, user: f.user, location: f.location, traveling_to: f.traveling_to_location }
        }
        "friend-update" => {
            let f = friend();
            PipelineEvent::FriendUpdate { user_id: f.user_id, user: f.user }
        }
        "friend-add" => {
            let f = friend();
            PipelineEvent::FriendAdded { user_id: f.user_id, user: f.user }
        }
        "friend-delete" => PipelineEvent::FriendRemoved { user_id: friend().user_id },
        "notification" => PipelineEvent::Notification(serde_json::from_value(content).ok()?),
        "notification-v2" | "notification-v2-update" => PipelineEvent::Notification(Notification::from_v2(&content)?),
        "user-update" => PipelineEvent::UserUpdate,
        k if k.starts_with("group-") => PipelineEvent::GroupsChanged { kind: env.kind.clone() },
        _ => PipelineEvent::Other { kind: env.kind, content: content.to_string() },
    })
}

/// Why [`run`] stopped for good.
#[derive(Debug, PartialEq, Eq)]
pub enum PipelineStop {
    /// The receiver was dropped; the app no longer wants events.
    Closed,
    /// VRChat refused the token: the user has to sign in again.
    Unauthorized,
}

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub url: String,
    pub user_agent: String,
    /// First wait before reconnecting; doubles up to `max_backoff`.
    pub min_backoff: Duration,
    pub max_backoff: Duration,
    /// How often to ping VRChat, and how long a silent connection is trusted: one that
    /// goes quiet for longer (after sleep, a network change, a dropped link) is replaced.
    pub ping_every: Duration,
    pub silence_limit: Duration,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            url: DEFAULT_PIPELINE_URL.into(),
            user_agent: crate::api::default_user_agent(),
            min_backoff: Duration::from_secs(5),
            max_backoff: Duration::from_secs(120),
            ping_every: Duration::from_secs(30),
            silence_limit: Duration::from_secs(75),
        }
    }
}

/// Stays connected, sending events to `events`, and reconnects with growing pauses when
/// the connection drops. Returns only when told to stop or when the token is rejected.
pub async fn run(config: PipelineConfig, auth_token: String, events: mpsc::Sender<PipelineEvent>) -> PipelineStop {
    let mut backoff = config.min_backoff;
    loop {
        let reason = match connect_and_read(&config, &auth_token, &events).await {
            Ok(Session::ReceiverGone) => return PipelineStop::Closed,
            Ok(Session::Ended { got_messages, reason }) => {
                if got_messages {
                    backoff = config.min_backoff;
                }
                reason
            }
            Err(WsError::Http(resp)) if resp.status() == 401 || resp.status() == 403 => return PipelineStop::Unauthorized,
            Err(e) => e.to_string(),
        };
        if events.send(PipelineEvent::Disconnected { reason }).await.is_err() {
            return PipelineStop::Closed;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(config.max_backoff);
    }
}

enum Session {
    ReceiverGone,
    Ended { got_messages: bool, reason: String },
}

async fn connect_and_read(config: &PipelineConfig, auth_token: &str, events: &mpsc::Sender<PipelineEvent>) -> Result<Session, WsError> {
    let mut url = reqwest::Url::parse(&config.url).map_err(|e| WsError::Url(tokio_tungstenite::tungstenite::error::UrlError::UnableToConnect(e.to_string())))?;
    url.query_pairs_mut().clear().append_pair("authToken", auth_token);
    let mut request = url.as_str().into_client_request()?;
    if let Ok(ua) = HeaderValue::from_str(&config.user_agent) {
        request.headers_mut().insert("User-Agent", ua);
    }
    let (mut socket, _) = match tokio::time::timeout(config.silence_limit, tokio_tungstenite::connect_async(request)).await {
        Ok(r) => r?,
        Err(_) => return Ok(Session::Ended { got_messages: false, reason: "connecting timed out".into() }),
    };
    if events.send(PipelineEvent::Connected).await.is_err() {
        return Ok(Session::ReceiverGone);
    }
    let mut got_messages = false;
    let mut pings = tokio::time::interval_at(tokio::time::Instant::now() + config.ping_every, config.ping_every);
    pings.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Anything from VRChat (an event, a pong, its own ping) shows the link is alive.
    let mut last_heard = tokio::time::Instant::now();
    loop {
        // Stop promptly when the app stops listening, even on a quiet connection.
        let msg = tokio::select! {
            msg = socket.next() => msg,
            _ = events.closed() => return Ok(Session::ReceiverGone),
            _ = pings.tick() => {
                if last_heard.elapsed() >= config.silence_limit {
                    return Ok(Session::Ended { got_messages, reason: format!("no reply from VRChat for {} s", last_heard.elapsed().as_secs()) });
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return Ok(Session::Ended { got_messages, reason: "couldn't reach VRChat".into() });
                }
                continue;
            }
        };
        let Some(msg) = msg else { return Ok(Session::Ended { got_messages, reason: "the connection closed".into() }) };
        last_heard = tokio::time::Instant::now();
        let text = match msg {
            Ok(Message::Text(t)) => t,
            Ok(Message::Close(_)) => return Ok(Session::Ended { got_messages, reason: "VRChat closed the connection".into() }),
            Ok(_) => continue, // pings are answered by the library; pongs just count as heard
            Err(e) => return Ok(Session::Ended { got_messages, reason: e.to_string() }),
        };
        got_messages = true;
        if let Some(ev) = parse_message(&text) {
            if events.send(ev).await.is_err() {
                return Ok(Session::ReceiverGone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn reads_newer_notifications() {
        let v: serde_json::Value = serde_json::from_str(r#"{"id":"n2","type":"group.invite","title":"Group invite","message":"You're invited to join Example Club",
            "createdAt":"2026-11-30T10:00:00Z","link":"group:grp_1","data":{"groupName":"Example Club","managerUserDisplayName":"Mod"},
            "responses":[{"type":"accept","data":"grp_1","text":"Join","icon":"check","textKey":null},{"type":"decline","data":"","text":"Decline","icon":"x","textKey":null}]}"#).unwrap();
        let n = Notification::from_v2(&v).unwrap();
        assert!(n.is_v2());
        assert_eq!(n.sender_username, "Mod");
        assert_eq!(n.message, "Group invite: You're invited to join Example Club");
        assert_eq!(n.group(), Some(("grp_1".into(), "Example Club".into())));
        assert_eq!(n.responses()[0], ("accept".into(), "grp_1".into()));
        let ev = r#"{"type":"notification-v2","content":"{\"id\":\"n3\",\"type\":\"group.announcement\",\"title\":\"News\",\"data\":{\"groupId\":\"grp_2\",\"groupName\":\"G\",\"announcementTitle\":\"News\"}}"}"#;
        let Some(PipelineEvent::Notification(n)) = parse_message(ev) else { panic!("expected a notification") };
        assert_eq!(n.group(), Some(("grp_2".into(), "G".into())));
    }

    #[test]
    fn group_membership_events_ask_for_a_groups_reload() {
        let ev = r#"{"type":"group-joined","content":"{\"groupId\":\"grp_1\"}"}"#;
        assert_eq!(parse_message(ev), Some(PipelineEvent::GroupsChanged { kind: "group-joined".into() }));
        let ev = r#"{"type":"group-left","content":"{\"groupId\":\"grp_1\"}"}"#;
        assert!(matches!(parse_message(ev), Some(PipelineEvent::GroupsChanged { .. })));
    }

    #[test]
    fn parses_friend_events_and_notifications() {
        let online = r#"{"type":"friend-online","content":"{\"userId\":\"usr_a\",\"location\":\"wrld_x:1~region(eu)\",\"user\":{\"id\":\"usr_a\",\"displayName\":\"A\"}}"}"#;
        match parse_message(online).unwrap() {
            PipelineEvent::FriendOnline { user_id, user, location } => {
                assert_eq!(user_id, "usr_a");
                assert_eq!(user.unwrap().display_name, "A");
                assert_eq!(location, "wrld_x:1~region(eu)");
            }
            other => panic!("unexpected {other:?}"),
        }
        let moved = r#"{"type":"friend-location","content":"{\"userId\":\"usr_a\",\"location\":\"traveling\",\"travelingToLocation\":\"wrld_y:2\"}"}"#;
        assert!(matches!(parse_message(moved), Some(PipelineEvent::FriendLocation { traveling_to, .. }) if traveling_to == "wrld_y:2"));
        let offline = r#"{"type":"friend-offline","content":"{\"userId\":\"usr_a\",\"platform\":\"\"}"}"#;
        assert_eq!(parse_message(offline), Some(PipelineEvent::FriendOffline { user_id: "usr_a".into() }));

        let invite = r#"{"type":"notification","content":"{\"id\":\"not_1\",\"type\":\"invite\",\"senderUserId\":\"usr_b\",\"senderUsername\":\"B\",\"message\":\"\",\"details\":{\"worldId\":\"wrld_z:3\",\"worldName\":\"Zed\"},\"created_at\":\"2026-11-04T21:00:00Z\"}"}"#;
        let Some(PipelineEvent::Notification(n)) = parse_message(invite) else { panic!("expected a notification") };
        assert_eq!((n.kind.as_str(), n.sender_username.as_str()), ("invite", "B"));
        assert_eq!(n.details["worldName"], "Zed");

        assert!(matches!(parse_message(r#"{"type":"brand-new-thing","content":"{}"}"#), Some(PipelineEvent::Other { .. })));
        assert_eq!(parse_message("not json"), None);
    }

    #[tokio::test]
    async fn delivers_events_and_reconnects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            // First connection: one event, then the server hangs up.
            for n in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_hdr_async(tcp, |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    assert!(req.uri().query().unwrap().contains("authToken=tok%2B1"), "token is sent, URL-encoded");
                    assert!(req.headers()["user-agent"].to_str().unwrap().starts_with("VRC-LC/"));
                    Ok(resp)
                })
                .await
                .unwrap();
                let msg = format!(r#"{{"type":"friend-offline","content":"{{\"userId\":\"usr_{n}\"}}"}}"#);
                ws.send(Message::Text(msg.into())).await.unwrap();
                if n == 0 {
                    ws.close(None).await.unwrap();
                } else {
                    // Keep the second connection open until the client goes away.
                    while ws.next().await.is_some() {}
                }
            }
        });

        let (tx, mut rx) = mpsc::channel(16);
        let config = PipelineConfig {
            url: format!("ws://{addr}/"),
            min_backoff: Duration::from_millis(10),
            max_backoff: Duration::from_millis(50),
            ..PipelineConfig::default()
        };
        let task = tokio::spawn(run(config, "tok+1".into(), tx));

        assert_eq!(rx.recv().await, Some(PipelineEvent::Connected));
        assert_eq!(rx.recv().await, Some(PipelineEvent::FriendOffline { user_id: "usr_0".into() }));
        assert!(matches!(rx.recv().await, Some(PipelineEvent::Disconnected { .. })), "says when the server hung up");
        assert_eq!(rx.recv().await, Some(PipelineEvent::Connected), "reconnected after the server hung up");
        assert_eq!(rx.recv().await, Some(PipelineEvent::FriendOffline { user_id: "usr_1".into() }));
        drop(rx);
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap(), PipelineStop::Closed);
    }

    #[tokio::test]
    async fn replaces_a_connection_that_goes_silent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                // Accept, then never read or answer pings: a dead link that looks open.
                held.push(tokio_tungstenite::accept_async(tcp).await.unwrap());
            }
        });
        let (tx, mut rx) = mpsc::channel(16);
        let config = PipelineConfig {
            url: format!("ws://{addr}/"),
            min_backoff: Duration::from_millis(10),
            max_backoff: Duration::from_millis(10),
            ping_every: Duration::from_millis(50),
            silence_limit: Duration::from_millis(150),
            ..PipelineConfig::default()
        };
        let task = tokio::spawn(run(config, "tok".into(), tx));
        async fn next(rx: &mut mpsc::Receiver<PipelineEvent>) -> Option<PipelineEvent> {
            tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("in time")
        }
        assert_eq!(next(&mut rx).await, Some(PipelineEvent::Connected));
        match next(&mut rx).await {
            Some(PipelineEvent::Disconnected { reason }) => assert!(reason.contains("no reply"), "{reason}"),
            other => panic!("expected a disconnect, got {other:?}"),
        }
        assert_eq!(next(&mut rx).await, Some(PipelineEvent::Connected), "reconnects");
        drop(rx);
        task.abort();
    }
}
