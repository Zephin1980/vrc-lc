//! Friends and the social side: the friends list, invites, friend requests,
//! notifications, saved messages, blocks and mutes, and notes.

use super::*;

/// Commands about friends; the account loop hands them over.
pub(super) async fn handle(st: &mut State, cmd: Command, send: &impl Fn(Update)) {
    match cmd {
        Command::RefreshFriends => refresh_friends(st, send).await,
        Command::InviteMyself { location } => match st.api.invite_myself(&location).await {
            Ok(()) => send(Update::Done("Invite sent to you in VRChat. Accept it in game to go there.".into())),
            Err(e) => report(st, e, "Couldn't send the invite", send).await,
        },
        Command::InviteFriend { user_id, location, message_slot } => match st.api.invite_user(&user_id, &location, message_slot).await {
            Ok(()) => send(Update::Done("Invite sent.".into())),
            Err(e) => report(st, e, "Couldn't send the invite", send).await,
        },
        Command::RequestInvite { user_id, message_slot } => match st.api.request_invite(&user_id, message_slot).await {
            Ok(()) => send(Update::Done("Invite requested.".into())),
            Err(e) => report(st, e, "Couldn't request an invite", send).await,
        },
        Command::SendFriendRequest { user_id } => match st.api.send_friend_request(&user_id).await {
            Ok(()) => send(Update::Done("Friend request sent.".into())),
            Err(e) => report(st, e, "Couldn't send the friend request", send).await,
        },
        Command::LoadNotifications => match st.api.all_notifications().await {
            Ok(mut list) => {
                list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                send(Update::Notifications(list));
            }
            Err(e) => report(st, e, "Couldn't load notifications", send).await,
        },
        Command::AcceptFriendRequest { notification_id } => match st.api.accept_friend_request(&notification_id).await {
            Ok(()) => {
                send(Update::Done("Friend request accepted.".into()));
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't accept the friend request", send).await,
        },
        Command::RespondNotification { notification_id, response_type, data } => {
            match st.api.respond_notification_v2(&notification_id, &response_type, &data).await {
                Ok(()) => {
                    send(Update::Done("Done.".into()));
                    if let Ok(list) = st.api.all_notifications().await {
                        send(Update::Notifications(list));
                    }
                }
                Err(e) => report(st, e, "Couldn't answer that notification", send).await,
            }
        }
        Command::DeleteNotification { notification_id } => match st.api.delete_notification_v2(&notification_id).await {
            Ok(()) => {
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't delete that notification", send).await,
        },
        Command::HideNotification { notification_id } => match st.api.hide_notification(&notification_id).await {
            Ok(()) => {
                if let Ok(list) = st.api.all_notifications().await {
                    send(Update::Notifications(list));
                }
            }
            Err(e) => report(st, e, "Couldn't dismiss the notification", send).await,
        },
        Command::LoadSavedMessages => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            let invite = st.api.saved_messages(&me, MessageKind::Invite).await;
            let request = st.api.saved_messages(&me, MessageKind::Request).await;
            match (invite, request) {
                (Ok(invite), Ok(request)) => send(Update::SavedMessages { invite, request }),
                (Err(e), _) | (_, Err(e)) => report(st, e, "Couldn't load your saved messages", send).await,
            }
        }
        Command::SetSavedMessage { kind, slot, text } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.set_saved_message(&me, kind, slot, text.trim()).await {
                Ok(_) => {
                    send(Update::Done("Message saved.".into()));
                    let invite = st.api.saved_messages(&me, MessageKind::Invite).await.unwrap_or_default();
                    let request = st.api.saved_messages(&me, MessageKind::Request).await.unwrap_or_default();
                    send(Update::SavedMessages { invite, request });
                }
                Err(e) => report(st, e, "Couldn't save the message", send).await,
            }
        }
        Command::Unfriend { user_id } => match st.api.unfriend(&user_id).await {
            Ok(()) => {
                send(Update::Done("Removed from your friends.".into()));
                refresh_friends(st, send).await;
            }
            Err(e) => report(st, e, "Couldn't remove that friend", send).await,
        },
        Command::LoadModerations => match st.api.player_moderations().await {
            Ok(list) => send(Update::Moderations(list)),
            Err(e) => report(st, e, "Couldn't load your blocks and mutes", send).await,
        },
        Command::Unmoderate { user_id, kind } => match st.api.unmoderate(&user_id, &kind).await {
            Ok(()) => {
                send(Update::Done("Undone.".into()));
                if let Ok(list) = st.api.player_moderations().await {
                    send(Update::Moderations(list));
                }
            }
            Err(e) => report(st, e, "Couldn't undo that", send).await,
        },
        Command::SetUserNote { user_id, note } => match st.api.set_user_note(&user_id, note.trim()).await {
            Ok(()) => send(Update::Done("VRChat note saved.".into())),
            Err(e) => report(st, e, "Couldn't save the note on VRChat", send).await,
        },
        Command::CreateInstance { world_id, access, region } => {
            let Some(owner) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.create_instance(&world_id, access, &region, &owner).await {
                Ok(inst) if !inst.location.is_empty() => send(Update::InstanceCreated { location: inst.location }),
                Ok(_) => send(Update::Problem("VRChat created the instance but didn't say where it is.".into())),
                Err(e) => report(st, e, "Couldn't start a new instance", send).await,
            }
        }
        _ => unreachable!("not a friends command"),
    }
}

pub(super) async fn refresh_friends(st: &mut State, send: &impl Fn(Update)) {
    send(Update::Busy("Loading friends…".into()));
    load_friends(st, send, false).await;
}

/// Loads the whole friends list. `quiet`: a background re-sync, so problems only go to the
/// log (a short outage shouldn't pop up an error every few minutes).
pub(super) async fn load_friends(st: &mut State, send: &impl Fn(Update), quiet: bool) {
    let online = st.api.friends(false).await;
    let offline = st.api.friends(true).await;
    st.friends_failed = !matches!((&online, &offline), (Ok(_), Ok(_)));
    match (online, offline) {
        (Ok(on), Ok(off)) => {
            let snapshot: Vec<FriendSnapshot> = on
                .iter()
                .chain(off.iter())
                .map(|u| FriendSnapshot { user_id: u.id.clone(), display_name: u.display_name.clone(), trust_rank: u.trust_rank().to_string() })
                .collect();
            st.friends = Friends::from_lists(on, off);
            if let Some(h) = &mut st.history {
                match h.record_friend_snapshot(Local::now().naive_local(), &snapshot) {
                    Ok(log) if !log.is_empty() => send(Update::FriendLog(log)),
                    Ok(_) => {}
                    Err(e) => send(Update::Problem(format!("Couldn't save the friend log: {e}"))),
                }
            }
            // Show the list at once (world names you've been to come from your history);
            // other worlds' names follow. Looking them up first, at VRChat's pace, kept the
            // friends panel empty for seconds.
            if st.world_names.is_empty() {
                if let Some(names) = st.history.as_ref().and_then(|h| h.world_names().ok()) {
                    st.world_names.extend(names);
                }
            }
            send(Update::Friends(views(st)));
            look_up_worlds(st);
        }
        (Err(ApiError::Unauthorized(_)), _) | (_, Err(ApiError::Unauthorized(_))) => session_expired(st, send).await,
        (Err(e), _) | (_, Err(e)) if quiet => crate::applog::warn(&format!("friends re-sync: {e}")),
        (Err(e), _) | (_, Err(e)) => send(Update::Problem(format!("Couldn't load friends: {e}"))),
    }
}

/// Fetches names for worlds friends are in that we don't know yet, in the background: one
/// at a time at the API's pace that took seconds, and on the account loop it held up every
/// command behind it (pictures included). The list is shown again when they're in.
pub(super) fn look_up_worlds(st: &mut State) {
    let wanted: HashSet<String> = st
        .friends
        .sorted()
        .iter()
        .filter_map(|f| match &f.presence {
            Presence::InGame { location } => Location::parse(location).map(|l| l.world_id),
            _ => None,
        })
        .filter(|id| !st.world_names.contains_key(id))
        .take(WORLD_LOOKUPS_PER_REFRESH)
        .collect();
    if wanted.is_empty() {
        return;
    }
    // One lookup job at a time; the next friends reload picks up whatever it missed.
    let Some(guard) = super::loads::InFlight::start(&st.in_flight, "job: world names".into()) else { return };
    let (api, out) = (st.api.clone(), st.out.clone());
    tokio::spawn(async move {
        let _guard = guard;
        // Side by side; the API client's pacing still spaces them (a burst, then ~2 a second).
        let mut lookups = tokio::task::JoinSet::new();
        for id in wanted {
            let api = api.clone();
            lookups.spawn(async move { api.world(&id).await.ok().map(|w| (id, w.name)) });
        }
        let mut names = HashMap::new();
        while let Some(found) = lookups.join_next().await {
            if let Ok(Some((id, name))) = found {
                names.insert(id, name);
            }
        }
        if !names.is_empty() {
            out.world_names(names);
        }
    });
}

pub(super) fn views(st: &State) -> Vec<FriendView> {
    st.friends
        .sorted()
        .into_iter()
        .map(|f| {
            let world_name = match &f.presence {
                Presence::InGame { location } => Location::parse(location).and_then(|l| st.world_names.get(&l.world_id).cloned()),
                _ => None,
            };
            FriendView { friend: f.clone(), world_name }
        })
        .collect()
}
