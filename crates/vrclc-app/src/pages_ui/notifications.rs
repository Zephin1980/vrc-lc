//! Notifications: the table, the details window, and answering them.

use super::*;

pub(super) fn notifications(ui: &MainWindow) {
    let filter = ui.global::<Pages>().get_notifications_filter();
    let q = query("notifications");
    let icons = ui.global::<Icons>();
    let (accept, decline, trash, eye, mail) = (icons.get_check(), icons.get_close(), icons.get_trash(), icons.get_eye(), icons.get_mail());
    let mut wanted = Vec::new();
    let mut groups_wanted = Vec::new();
    let rows = with_state(|st| {
        let list = logged("notifications", st.history.as_ref().map(|h| h.notifications(2000)));
        list.into_iter()
            .filter_map(|n_| {
                let (label, idx) = notification_kind(&n_.kind);
                let world = n_.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let location = n_.details.get("worldId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let full = as_notification(&n_);
                let group = full
                    .group()
                    .map(|(_, name)| name)
                    .or_else(|| n_.details.get("groupName").and_then(|v| v.as_str()).map(str::to_string))
                    .unwrap_or_default();
                let answers = full.responses();
                let offers = |t: &str| answers.iter().any(|(k, _)| k == t);
                let message = match n_.kind.as_str() {
                    "invite" if !location.is_empty() => {
                        let access = Location::parse(&location).map(|l| format!(" · {}", l.access)).unwrap_or_default();
                        format!("{world}{access}")
                    }
                    _ if !n_.message.is_empty() => n_.message.clone(),
                    _ => world.clone(),
                };
                if (filter != 0 && filter != idx) || !matches(&q, &[&n_.sender, &message, &group]) {
                    return None;
                }
                // The notification's own picture, else its group's icon, else the sender's.
                let photo_url = match n_.details.get("imageUrl").and_then(|v| v.as_str()).filter(|u| !u.is_empty()) {
                    Some(u) => u.to_string(),
                    None => match full.group() {
                        Some((gid, _)) => match st.group_icons.get(&gid) {
                            Some(icon) => icon.clone(),
                            None => {
                                groups_wanted.push(gid);
                                String::new()
                            }
                        },
                        None => person_info(st, &n_.sender_id).map(|u| u.icon_url().to_string()).unwrap_or_default(),
                    },
                };
                let photo = picture(st, &photo_url, ICON_PX, &mut wanted);
                let done = n_.state == "done";
                let read = n_.state == "read";
                let can_answer = !done && (matches!(n_.kind.as_str(), "invite" | "requestInvite" | "friendRequest") || offers("accept"));
                let can_decline = !done && (!full.is_v2() || offers("decline"));
                Some(Row {
                    // One line in the table; the whole message is in the details window.
                    keys: vec![time_key(n_.time), t(label), t(&n_.sender), t(&group), n(0), t(&message), n(0), n(0), n(0), n(0)],
                    cells: vec![
                        text(fmt_dt(n_.time)),
                        pill(label),
                        name(n_.sender.clone()),
                        name(group),
                        pic(photo),
                        text(one_line(&message)),
                        if can_answer { button(accept.clone(), "Accept / reply") } else { text("") },
                        if can_decline { button(decline.clone(), "Decline") } else { text("") },
                        if done {
                            dim("Done")
                        } else if read {
                            button(mail.clone(), "Mark unread")
                        } else {
                            button(eye.clone(), "Mark read")
                        },
                        button(trash.clone(), "Delete"),
                    ],
                    dim: done || read,
                    expand: None,
                    payload: Payload::Notification(n_.id.clone()),
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    show_table(
        ui,
        "notifications",
        &[col("Date", 120.0, true), col("Type", 120.0, true), col("User", 160.0, true), col("Group", 140.0, true), col("Photo", 44.0, false), stretch("Message", 240.0, true), col("", 30.0, false), col("", 30.0, false), col("", 40.0, false), col("", 30.0, false)],
        rows,
        0,
    );
    show_note(ui);
    finish(wanted);
    // Group icons: one lookup per group, ever.
    for group_id in groups_wanted {
        if GROUP_ICONS_ASKED.with(|a| a.borrow_mut().insert(group_id.clone())) {
            send(Command::LoadGroupName { group_id });
        }
    }
}

thread_local! {
    static GROUP_ICONS_ASKED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// The Notifications table's columns as actions (`notification_action` numbers them as
/// they were before the Photo column: Date, Type, User, Group, Message, accept, decline,
/// read, delete).
pub(super) fn notification_column(c: i32) -> i32 {
    if c >= 5 { c - 1 } else { c }
}

/// Line breaks and runs of spaces as single spaces, so a table row stays one line.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

thread_local! {
    /// The notification open in the details window.
    pub(super) static OPEN_NOTE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Opens a notification's details window; opening it marks it read.
pub(super) fn open_note(ui: &MainWindow, id: &str) {
    with_state(|st| {
        if let Some(h) = st.history.as_mut()
            && h.notifications(5000).ok().and_then(|v| v.into_iter().find(|x| x.id == id)).is_some_and(|n_| n_.state == "new")
        {
            let _ = h.set_notification_state(id, "read");
        }
    });
    OPEN_NOTE.with(|o| *o.borrow_mut() = Some(id.to_string()));
    ui.global::<Pages>().set_note_open(true);
    refresh(ui);
    crate::account_ui::show_notices(ui);
}

/// Fills the details window from the open notification, or closes it if that's gone.
pub(super) fn show_note(ui: &MainWindow) {
    let g = ui.global::<Pages>();
    if !g.get_note_open() {
        return;
    }
    let Some(id) = OPEN_NOTE.with(|o| o.borrow().clone()) else { return };
    let mut wanted = Vec::new();
    let view = with_state(|st| {
        let n_ = st.history.as_ref().and_then(|h| h.notifications(5000).ok()).and_then(|v| v.into_iter().find(|x| x.id == id))?;
        Some(note_view(st, &n_, &mut wanted))
    })
    .flatten();
    finish(wanted);
    match view {
        Some(v) => g.set_note(v),
        None => g.set_note_open(false),
    }
}

pub(super) fn note_view(st: &UiState, n_: &StoredNotification, wanted: &mut Vec<PictureRequest>) -> crate::NoteView {
    let full = as_notification(n_);
    let d = |k: &str| n_.details.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let inner = |k: &str| n_.details.pointer(&format!("/details/{k}")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (label, _) = notification_kind(&n_.kind);
    let group = full.group().map(|(_, name)| name).filter(|n| !n.is_empty()).or_else(|| Some(d("groupName")).filter(|n| !n.is_empty())).unwrap_or_default();
    // Newer notifications have their own title and message; older ones only a message,
    // and invites carry their note in the details.
    let (title, mut message) = if full.is_v2() { (d("title"), d("message")) } else { (String::new(), n_.message.clone()) };
    if message.is_empty() && title.is_empty() {
        message = n_.message.clone();
    }
    for k in ["inviteMessage", "requestMessage", "responseMessage"] {
        let extra = [d(k), inner(k)].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
        if !extra.is_empty() && !message.contains(&extra) {
            message = if message.is_empty() { extra } else { format!("{message}\n\n{extra}") };
        }
    }
    let world = [d("worldName"), inner("worldName")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let location = [d("worldId"), inner("worldId")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let place = if location.is_empty() {
        String::new()
    } else {
        let access = Location::parse(&location).map(|l| format!(" · {}", l.access)).unwrap_or_default();
        format!("{}{access}", if world.is_empty() { "A world" } else { world.as_str() })
    };
    let image_url = d("imageUrl");
    let pic = picture(st, &image_url, PICTURE_PX, wanted);
    let done = n_.state == "done";
    let answers = full.responses();
    let offers = |t: &str| answers.iter().any(|(k, _)| k == t);
    let accept_label = if done {
        ""
    } else {
        match n_.kind.as_str() {
            "invite" => "Join",
            "requestInvite" => "Invite them",
            "friendRequest" => "Accept",
            _ if offers("accept") => "Accept",
            _ => "",
        }
    };
    let decline_label = if done || (full.is_v2() && !offers("decline")) {
        ""
    } else if matches!(n_.kind.as_str(), "invite" | "requestInvite" | "friendRequest") || full.is_v2() {
        "Decline"
    } else {
        "Dismiss"
    };
    crate::NoteView {
        kind: label.into(),
        date: fmt_full(n_.time).into(),
        sender: if n_.sender_id.is_empty() { String::new() } else { n_.sender.clone() }.into(),
        group: if full.group().is_some() { if group.is_empty() { "Group".to_string() } else { group } } else { String::new() }.into(),
        title: title.into(),
        message: message.trim().to_string().into(),
        place: place.into(),
        has_picture: pic.is_some(),
        picture: pic.unwrap_or_default(),
        state: match n_.state.as_str() {
            "done" => "Done",
            "read" => "Read",
            _ => "New",
        }
        .into(),
        accept_label: accept_label.into(),
        decline_label: decline_label.into(),
        read: n_.state == "read",
        done,
    }
}

/// A notification kind's label and its place in the Type filter.
pub(super) fn notification_kind(kind: &str) -> (&'static str, i32) {
    match kind {
        "invite" => ("Invite", 1),
        "requestInvite" => ("Invite request", 2),
        "friendRequest" => ("Friend request", 3),
        "group.invite" | "group.joinRequest" => ("Group invite", 4),
        "group.announcement" | "group.post" => ("Group announcement", 5),
        "group.event.created" | "group.event.starting" | "event.announcement" => ("Group event", 6),
        k if k.starts_with("group") => ("Group change", 7),
        _ => ("Other", 8),
    }
}

/// A stored notification back in the API's shape (for its group and answers).
pub(super) fn as_notification(n: &StoredNotification) -> vrclc_core::pipeline::Notification {
    vrclc_core::pipeline::Notification {
        id: n.id.clone(),
        kind: n.kind.clone(),
        sender_user_id: n.sender_id.clone(),
        sender_username: n.sender.clone(),
        message: n.message.clone(),
        details: n.details.clone(),
        created_at: String::new(),
    }
}

/// Marks every new notification read (page button and the bell's list).
pub(crate) fn mark_all_notifications_read(ui: &MainWindow) {
    with_state(|st| {
        if let Some(h) = st.history.as_mut() {
            let _ = h.mark_all_notifications_read();
        }
    });
    refresh(ui);
    crate::account_ui::show_notices(ui);
}

/// Does what a notification's column asks: 5 accept, 6 decline, 7 read/unread, 8 delete;
/// other columns open the sender or group. Also used by the bell's list.
pub(crate) fn notification_action(ui: &MainWindow, id: &str, c: i32) {
    let Some(n_) = with_state(|st| st.history.as_ref().and_then(|h| h.notifications(5000).ok()).and_then(|v| v.into_iter().find(|x| x.id == id))).flatten() else { return };
    let set_state = |state: &str| {
        with_state(|st| {
            if let Some(h) = st.history.as_mut() {
                let _ = h.set_notification_state(&n_.id, state);
            }
        });
    };
    if c == 7 {
        if n_.state != "done" {
            set_state(if n_.state == "read" { "new" } else { "read" });
        }
        refresh(ui);
        crate::account_ui::show_notices(ui);
        return;
    }
    let full = as_notification(&n_);
    if full.is_v2() {
        let answer = |t: &str| full.responses().into_iter().find(|(k, _)| k == t);
        match c {
            5 | 6 => {
                let Some((kind, data)) = answer(if c == 5 { "accept" } else { "decline" }) else { return };
                send(Command::RespondNotification { notification_id: n_.id.clone(), response_type: kind, data });
                set_state("done");
            }
            8 => {
                send(Command::DeleteNotification { notification_id: n_.id.clone() });
                set_state("removed");
            }
            3 => {
                if let Some((id, name)) = full.group() {
                    open_payload(ui, Payload::Group { id, name });
                }
                return;
            }
            _ => {
                if !n_.sender_id.is_empty() {
                    open_payload(ui, Payload::Person { id: n_.sender_id.clone(), name: n_.sender.clone() });
                } else if let Some((id, name)) = full.group() {
                    open_payload(ui, Payload::Group { id, name });
                }
                return;
            }
        }
        refresh(ui);
        crate::account_ui::show_notices(ui);
        return;
    }
    match c {
        5 => {
            match n_.kind.as_str() {
                "friendRequest" => send(Command::AcceptFriendRequest { notification_id: n_.id.clone() }),
                "invite" => {
                    if let Some(loc) = n_.details.get("worldId").and_then(|v| v.as_str()) {
                        crate::account_ui::join_location(ui, loc.to_string());
                    }
                    send(Command::HideNotification { notification_id: n_.id.clone() });
                }
                "requestInvite" => {
                    let here = with_state(|st| st.my_location.borrow().clone()).flatten();
                    match here {
                        Some(location) => send(Command::InviteFriend { user_id: n_.sender_id.clone(), location, message_slot: None }),
                        None => {
                            toast(ui, "VRC-LC doesn't know which instance you're in yet.");
                            return;
                        }
                    }
                }
                _ => return,
            }
            set_state("done");
        }
        6 => {
            send(Command::HideNotification { notification_id: n_.id.clone() });
            set_state("done");
        }
        8 => {
            send(Command::HideNotification { notification_id: n_.id.clone() });
            set_state("removed");
        }
        _ => {
            if !n_.sender_id.is_empty() {
                open_payload(ui, Payload::Person { id: n_.sender_id.clone(), name: n_.sender.clone() });
            }
            return;
        }
    }
    refresh(ui);
    crate::account_ui::show_notices(ui);
}
