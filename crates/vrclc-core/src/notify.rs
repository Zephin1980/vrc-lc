//! Deciding which events deserve a notification. The same types go to the desktop and to
//! VR pop-ups; whether each of those is on is the frontend's job.

use crate::account::Update;
use crate::friend_history::FriendLogKind;
use crate::friends::FriendChange;
use crate::settings::NotificationSettings;

/// A desktop notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotice {
    pub title: String,
    pub body: String,
}

fn notice(title: impl Into<String>, body: impl Into<String>) -> Vec<DesktopNotice> {
    vec![DesktopNotice { title: title.into(), body: body.into() }]
}

/// The notifications an update should produce under these settings (types only; the
/// desktop and VR switches are checked by whoever shows them).
pub fn notices_for(update: &Update, settings: &NotificationSettings) -> Vec<DesktopNotice> {
    match update {
        Update::Notification(n) => {
            let who = &n.sender_username;
            let world = n.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("");
            match n.kind.as_str() {
                "invite" if settings.invites => {
                    notice(format!("{who} invited you"), if world.is_empty() { n.message.clone() } else { format!("to {world}") })
                }
                "requestInvite" if settings.invite_requests => notice(format!("{who} asked for an invite"), n.message.clone()),
                "friendRequest" if settings.friend_requests => notice(format!("{who} sent a friend request"), String::new()),
                _ => Vec::new(),
            }
        }
        Update::FriendChange { change, .. } => match change {
            FriendChange::CameOnline { name, .. } if settings.friend_online => notice(format!("{name} is online"), String::new()),
            FriendChange::WentOffline { name, .. } if settings.friend_offline => notice(format!("{name} went offline"), String::new()),
            _ => Vec::new(),
        },
        Update::FriendLog(entries) if settings.friendship_changes => entries
            .iter()
            .filter_map(|e| match &e.kind {
                FriendLogKind::Added => Some(DesktopNotice { title: format!("{} is now your friend", e.display_name), body: String::new() }),
                FriendLogKind::Removed => Some(DesktopNotice { title: format!("{} is no longer your friend", e.display_name), body: String::new() }),
                // Renames and trust changes are quiet; they show in the friendship log.
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Notification;
    use chrono::NaiveDateTime;

    fn invite() -> Update {
        Update::Notification(Notification {
            kind: "invite".into(),
            sender_username: "Ann".into(),
            details: serde_json::json!({ "worldName": "Cozy Cabin" }),
            ..Default::default()
        })
    }

    #[test]
    fn defaults_notify_invites_but_not_every_login() {
        let s = NotificationSettings::default();
        assert_eq!(notices_for(&invite(), &s), notice("Ann invited you", "to Cozy Cabin"));
        let online = Update::FriendChange {
            time: NaiveDateTime::default(),
            change: FriendChange::CameOnline { user_id: "usr_a".into(), name: "Ann".into(), location: "wrld_x:1".into() },
        };
        assert!(notices_for(&online, &s).is_empty());
        let loud = NotificationSettings { friend_online: true, ..s.clone() };
        assert_eq!(notices_for(&online, &loud).len(), 1);
        let no_invites = NotificationSettings { invites: false, ..s };
        assert!(notices_for(&invite(), &no_invites).is_empty());
    }
}
