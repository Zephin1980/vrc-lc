//! Groups: your groups list, a group's page, running a group, bans and membership.

use super::*;

/// Commands about groups; the account loop hands them over.
pub(super) async fn handle(st: &mut State, cmd: Command, send: &impl Fn(Update)) {
    match cmd {
        Command::LoadMyGroups => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match my_groups(&st.api, &me).await {
                Ok((list, _)) => send(Update::MyGroups(list)),
                Err(e) => report(st, e, "Couldn't load your groups", send).await,
            }
        }
        Command::GroupAdmin { group_id, action } => {
            let done = match group_admin(&st.api, &group_id, action).await {
                Ok(done) => done,
                Err(e) => return report(st, e, "VRChat didn't make that change", send).await,
            };
            crate::applog::info(&format!("group {group_id}: {done}"));
            send(Update::Done(done));
            reload_group(st, &group_id, send).await;
        }
        Command::BanFromGroup { group_id, user_id } => match st.api.ban_from_group(&group_id, &user_id).await {
            Ok(()) => {
                send(Update::Done("Banned.".into()));
                let bans = all_bans(&st.api, &group_id).await;
                send(Update::GroupBans { group_id, bans });
            }
            Err(e) => report(st, e, "Couldn't ban that user", send).await,
        },
        Command::UnbanFromGroup { group_id, user_id } => match st.api.unban_from_group(&group_id, &user_id).await {
            Ok(()) => {
                send(Update::Done("Unbanned.".into()));
                let bans = all_bans(&st.api, &group_id).await;
                send(Update::GroupBans { group_id, bans });
            }
            Err(e) => report(st, e, "Couldn't unban that user", send).await,
        },
        Command::ImportBans { group_id, user_ids } => {
            let already: HashSet<String> = all_bans(&st.api, &group_id).await.unwrap_or_default().into_iter().map(|b| b.user_id).collect();
            let todo: Vec<&String> = user_ids.iter().filter(|id| !already.contains(*id)).collect();
            let (mut done, mut failed) = (0, 0);
            for (i, id) in todo.iter().enumerate() {
                send(Update::Busy(format!("Banning {} of {}…", i + 1, todo.len())));
                match st.api.ban_from_group(&group_id, id).await {
                    Ok(()) => done += 1,
                    Err(ApiError::Unauthorized(_)) => return session_expired(st, send).await,
                    Err(_) => failed += 1,
                }
            }
            let skipped = user_ids.len() - todo.len();
            send(Update::Done(format!("Import finished: {done} banned, {skipped} already banned, {failed} failed.")));
            let bans = all_bans(&st.api, &group_id).await;
            send(Update::GroupBans { group_id, bans });
        }
        Command::GroupMembership { group_id, action } => {
            let result = match action {
                Membership::Join => st.api.join_group(&group_id).await.map(|status| match status.as_str() {
                    "requested" => "Asked to join. The group's moderators will decide.",
                    _ => "Joined the group.",
                }),
                Membership::Leave => st.api.leave_group(&group_id).await.map(|()| "Left the group."),
                Membership::CancelRequest => st.api.cancel_group_request(&group_id).await.map(|()| "Join request taken back."),
            };
            match result {
                Ok(done) => {
                    crate::applog::info(&format!("group {group_id}: {done}"));
                    send(Update::Done(done.into()));
                    reload_my_groups(st, send).await;
                    reload_group(st, &group_id, send).await;
                }
                Err(e) => report(st, e, "VRChat didn't change your membership", send).await,
            }
        }
        Command::RepresentGroup { group_id, on } => match st.api.represent_group(&group_id, on).await {
            Ok(()) => {
                send(Update::Done(if on { "This group now shows on your profile." } else { "This group no longer shows on your profile." }.into()));
                if let Some(me) = st.me.as_ref().map(|m| m.id.clone()) {
                    if let Ok((list, represented)) = my_groups(&st.api, &me).await {
                        send(Update::MyGroups(list));
                        // Your profile's Represented Group card.
                        if let Some(group) = represented {
                            send(Update::Represented { user_id: me, group });
                        }
                    }
                }
            }
            Err(e) => report(st, e, "Couldn't change which group you represent", send).await,
        },
        Command::SetGroupSubscriptions { group_id, posts, events } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.set_group_subscriptions(&group_id, &me, posts, events).await {
                Ok(()) => {
                    crate::applog::info(&format!("group {group_id}: subscriptions posts {posts:?} events {events:?}"));
                    let what = match (posts, events) {
                        (Some(true), _) => "You'll now get this group's posts.",
                        (Some(false), _) => "You won't get this group's posts any more.",
                        (_, Some(true)) => "You'll now hear about this group's events.",
                        _ => "You won't hear about this group's events any more.",
                    };
                    send(Update::Done(what.into()));
                }
                Err(e) => report(st, e, "Couldn't change your subscriptions to this group", send).await,
            }
            // Either way, show what VRChat has now.
            reload_group(st, &group_id, send).await;
        }
        Command::SetMembershipVisibility { group_id, visibility } => {
            let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
            match st.api.set_membership_visibility(&group_id, &me, &visibility).await {
                Ok(()) => {
                    crate::applog::info(&format!("group {group_id}: membership visibility {visibility}"));
                    send(Update::Done(
                        match visibility.as_str() {
                            "visible" => "Everyone can now see you're in this group.",
                            "friends" => "Only your friends can now see you're in this group.",
                            _ => "Your membership in this group is now hidden.",
                        }
                        .into(),
                    ));
                    // Hiding the group you represent takes it off your profile too.
                    if let Ok((list, represented)) = my_groups(&st.api, &me).await {
                        send(Update::MyGroups(list));
                        if let Some(group) = represented {
                            send(Update::Represented { user_id: me, group });
                        }
                    }
                    // The group page's Member Info card.
                    reload_group(st, &group_id, send).await;
                }
                Err(e) => report(st, e, "Couldn't change who sees you're in this group", send).await,
            }
        }
        _ => unreachable!("not a groups command"),
    }
}

/// After a change: reload the open group, reporting a failure.
pub(super) async fn reload_group(st: &mut State, group_id: &str, send: &impl Fn(Update)) {
    if let Err(e) = load_group(&st.api, group_id, send).await {
        report(st, e, "Couldn't load that group", send).await;
    }
}

/// Loads a group's page: shown after the group itself arrives, then filled in.
pub(super) async fn load_group(api: &ApiClient, group_id: &str, send: &impl Fn(Update)) -> Result<(), ApiError> {
    let started = std::time::Instant::now();
    // One request for the group itself (the JSON tab and the typed record come from the
    // same answer), shown at once; the rest follows together.
    let json = api.group_json(group_id).await?;
    let group: crate::api::Group = serde_json::from_value(json.clone()).unwrap_or_default();
    let permissions: Vec<String> = json
        .pointer("/myMember/permissions")
        .and_then(|p| p.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    // Bans and join requests are for members with rights; anyone else is always refused.
    let member = json.get("myMember").is_some_and(|m| !m.is_null());
    let first = GroupDetail { group: group.clone(), json: json.clone(), permissions: permissions.clone(), ..GroupDetail::default() };
    send(Update::GroupDetail(Box::new(first)));

    let gallery = json.pointer("/galleries/0/id").and_then(|v| v.as_str()).map(str::to_string);
    let (posts, members, bans, announcement, roles, photos, events, requests) = tokio::join!(
        async { api.group_posts(group_id).await.unwrap_or_default() },
        async { api.group_members(group_id, 0).await.unwrap_or_default() },
        async { if member { all_bans(api, group_id).await } else { None } },
        async { api.group_announcement(group_id).await.ok().flatten() },
        async { api.group_roles(group_id).await.unwrap_or_default() },
        async {
            match &gallery {
                Some(g) => api.group_gallery_images(group_id, g).await.unwrap_or_default(),
                None => Vec::new(),
            }
        },
        async { api.group_events(group_id).await.unwrap_or_default() },
        async {
            if crate::api::has_permission(&permissions, "group-members-manage") { api.group_join_requests(group_id).await.ok() } else { None }
        },
    );
    crate::applog::info(&format!("group {group_id} loaded in {:.1}s", started.elapsed().as_secs_f32()));
    send(Update::GroupDetail(Box::new(GroupDetail { group, posts, members, bans, json, announcement, roles, photos, permissions, events, requests })));
    Ok(())
}

/// Does one group admin action; the answer is what to tell the user.
pub(super) async fn group_admin(api: &ApiClient, group_id: &str, action: GroupAction) -> Result<String, ApiError> {
    Ok(match action {
        GroupAction::UpdateInfo(changes) => {
            api.update_group(group_id, &changes).await?;
            "Group info saved.".into()
        }
        GroupAction::SetPicture { banner, path } => {
            let png = tokio::task::spawn_blocking(move || picture_as_png(&path)).await.map_err(|e| ApiError::Decode(e.to_string()))?.map_err(ApiError::Decode)?;
            let file_id = api.upload_image(png, if banner { "gallery" } else { "icon" }).await?;
            let key = if banner { "bannerId" } else { "iconId" };
            api.update_group(group_id, &serde_json::json!({ key: file_id })).await?;
            if banner { "Banner changed." } else { "Icon changed." }.into()
        }
        GroupAction::Announce { title, text, notify } => {
            api.create_group_announcement(group_id, &title, &text, notify).await?;
            "Announcement posted.".into()
        }
        GroupAction::RemoveAnnouncement => {
            api.delete_group_announcement(group_id).await?;
            "Announcement removed.".into()
        }
        GroupAction::Post { title, text, visibility, notify } => {
            api.create_group_post(group_id, &title, &text, &visibility, notify).await?;
            "Posted.".into()
        }
        GroupAction::DeletePost { post_id } => {
            api.delete_group_post(group_id, &post_id).await?;
            "Post deleted.".into()
        }
        GroupAction::CreateEvent(event) => {
            api.create_group_event(group_id, &event).await?;
            "Event created.".into()
        }
        GroupAction::DeleteEvent { event_id } => {
            api.delete_group_event(group_id, &event_id).await?;
            "Event deleted.".into()
        }
        GroupAction::SaveRole { role_id, role } => {
            api.save_group_role(group_id, &role_id, &role).await?;
            if role_id.is_empty() { "Role created." } else { "Role saved." }.into()
        }
        GroupAction::DeleteRole { role_id } => {
            api.delete_group_role(group_id, &role_id).await?;
            "Role deleted.".into()
        }
        GroupAction::SetMemberRole { user_id, role_id, on } => {
            api.set_group_member_role(group_id, &user_id, &role_id, on).await?;
            if on { "Role given." } else { "Role taken away." }.into()
        }
        GroupAction::Kick { user_id } => {
            api.kick_group_member(group_id, &user_id).await?;
            "Removed from the group.".into()
        }
        GroupAction::AnswerJoinRequest { user_id, accept, block } => {
            api.answer_group_join_request(group_id, &user_id, accept, block).await?;
            match (accept, block) {
                (true, _) => "Request accepted.",
                (false, true) => "Request rejected and blocked.",
                (false, false) => "Request rejected.",
            }
            .into()
        }
    })
}

/// Reads a picture file (PNG, JPEG or WebP) and turns it into the PNG VRChat takes.
pub(super) fn picture_as_png(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let img = image::open(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| format!("couldn't make a PNG: {e}"))?;
    Ok(out.into_inner())
}

/// The whole ban list, or `None` if you can't see it.
pub(super) async fn all_bans(api: &ApiClient, group_id: &str) -> Option<Vec<GroupMember>> {
    let mut all = Vec::new();
    loop {
        let page = api.group_bans(group_id, all.len()).await.ok()?;
        let done = page.len() < 100;
        all.extend(page);
        if done || all.len() >= 5000 {
            return Some(all);
        }
    }
}

/// Reloads the groups you belong to in the background; problems only go to the log.
pub(super) async fn reload_my_groups(st: &mut State, send: &impl Fn(Update)) {
    let Some(me) = st.me.as_ref().map(|m| m.id.clone()) else { return };
    match my_groups(&st.api, &me).await {
        Ok((list, _)) => send(Update::MyGroups(list)),
        Err(e) => crate::applog::warn(&format!("reloading your groups: {e}")),
    }
}

/// Your groups, with "on your profile" taken from VRChat's represented-group answer: the
/// list's own flag can lag a moment behind a change, which left the group page's button
/// showing the old choice. Also gives that answer (`None` if it couldn't be had).
pub(super) async fn my_groups(api: &ApiClient, me: &str) -> Result<(Vec<crate::api::MyGroup>, Option<Option<crate::api::RepresentedGroup>>), ApiError> {
    let (list, represented) = tokio::join!(api.my_groups(me), api.represented_group(me));
    let mut list = list?;
    let represented = represented.ok();
    if let Some(rep) = &represented {
        for g in &mut list {
            g.is_representing = rep.as_ref().is_some_and(|r| r.group_id == g.group_id);
        }
    }
    Ok((list, represented))
}
