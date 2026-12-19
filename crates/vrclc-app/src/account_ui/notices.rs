//! The bell's list of notifications.

use super::*;

/// Whether a notification still needs looking at (the newer kind say when they're seen).
/// The bell: its count and list are VRChat's unseen notifications that you haven't marked
/// read, answered or deleted here.
pub(crate) fn show_notices(ui: &MainWindow) {
    let Some((rows, ids)) = with_state(|st| {
        let states = st.history.as_ref().and_then(|h| h.notification_states().ok()).unwrap_or_default();
        let open: Vec<&Notification> = st.notices.iter().filter(|n| unseen(n) && states.get(&n.id).is_none_or(|s| s == "new")).collect();
        let rows: Vec<NoticeRow> = open
            .iter()
            .map(|n| NoticeRow { time: notice_time(&n.created_at).into(), text: describe_notification(n).into(), can_accept: n.kind == "friendRequest" })
            .collect();
        let ids: Vec<String> = open.iter().map(|n| n.id.clone()).collect();
        st.notice_ids = ids.clone();
        (rows, ids)
    }) else {
        return;
    };
    ui.set_unread(ids.len() as i32);
    ui.set_notices(ModelRc::new(VecModel::from(rows)));
}

pub(super) fn describe_notification(n: &Notification) -> String {
    let world = n.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("");
    match n.kind.as_str() {
        "invite" if !world.is_empty() => format!("{} invited you to {world}", n.sender_username),
        "invite" => format!("{} invited you", n.sender_username),
        "requestInvite" => format!("{} asked for an invite", n.sender_username),
        "friendRequest" => format!("{} sent you a friend request", n.sender_username),
        _ if n.is_v2() => n.message.clone(),
        other => format!("{} sent a notification ({other})", n.sender_username),
    }
}

pub(super) fn unseen(n: &Notification) -> bool {
    !n.is_v2() || !n.details.get("seen").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// "21:05" or "Nov 3" from an API timestamp such as `2026-11-03T21:05:00.000Z`.
pub(super) fn notice_time(created_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|t| day_time(t.with_timezone(&Local).naive_local()))
        .unwrap_or_default()
}
