//! VRChat's live connection (the pipeline): starting it, following its events, and
//! the connection health shown in the status bar.

use super::*;

pub(super) fn start_pipeline(st: &mut State) {
    stop_pipeline(st);
    let Some(token) = st.api.session_tokens().auth else { return };
    let (tx, rx) = mpsc::channel(256);
    let handle = tokio::spawn(pipeline::run(st.pipeline_config.clone(), token, tx));
    st.pipeline = Some((handle, rx));
    st.pipeline_was_connected = false;
}

pub(super) fn stop_pipeline(st: &mut State) {
    if let Some((handle, _)) = st.pipeline.take() {
        handle.abort();
    }
}

/// Sends the connection health if it changed.
pub(super) fn report_health(st: &mut State, send: &impl Fn(Update)) {
    if let Some((ok, detail)) = st.api.reachability() {
        st.health.servers = Some(ok);
        st.health.servers_detail = detail;
    }
    if st.pipeline.is_none() && st.health.live {
        st.health.live = false;
        st.health.live_since = Some(Local::now().naive_local());
        st.health.live_detail = "signed out".into();
    }
    if st.health != st.health_sent {
        st.health_sent = st.health.clone();
        send(Update::Health(st.health.clone()));
    }
}

pub(super) async fn handle_pipeline(st: &mut State, ev: PipelineEvent, send: &impl Fn(Update)) {
    st.health.live_events += 1;
    match &ev {
        PipelineEvent::Connected => {
            crate::applog::info(if st.pipeline_was_connected { "live updates: reconnected" } else { "live updates: connected" });
            st.health.live = true;
            st.health.live_since = Some(Local::now().naive_local());
            st.health.live_detail.clear();
        }
        PipelineEvent::Disconnected { reason } => {
            crate::applog::warn(&format!("live updates: disconnected ({reason}); reconnecting"));
            st.health.live = false;
            st.health.live_since = Some(Local::now().naive_local());
            st.health.live_detail = reason.clone();
        }
        _ => {}
    }
    match &ev {
        // After a reconnect we may have missed events; reload the list. The first
        // connection follows a fresh load, so skip that one.
        PipelineEvent::Connected => {
            if std::mem::replace(&mut st.pipeline_was_connected, true) {
                refresh_friends(st, send).await;
                reload_my_groups(st, send).await;
            }
        }
        PipelineEvent::GroupsChanged { kind } => {
            crate::applog::info(&format!("live updates: {kind}; reloading your groups"));
            reload_my_groups(st, send).await;
        }
        PipelineEvent::Notification(n) => send(Update::Notification(n.clone())),
        PipelineEvent::UserUpdate => {
            if let Ok(Login::SignedIn(me)) = st.api.current_user().await {
                crate::applog::info(&format!("your profile changed on VRChat: status {:?} {:?}", me.status, me.status_description));
                st.me = Some(me.clone());
                send(Update::Me(me));
            }
        }
        _ => {
            let changes = st.friends.apply_all(&ev);
            let any = !changes.is_empty();
            for change in changes {
                if let FriendChange::CameOnline { location, .. } | FriendChange::Moved { location, .. } = &change {
                    if let Some(loc) = Location::parse(location) {
                        if !st.world_names.contains_key(&loc.world_id) {
                            if let Ok(w) = st.api.world(&loc.world_id).await {
                                st.world_names.insert(loc.world_id, w.name);
                            }
                        }
                    }
                }
                let time = Local::now().naive_local();
                if let Some(h) = &mut st.history {
                    let _ = h.record_friend_change(time, &change);
                }
                send(Update::FriendChange { time, change });
            }
            if any {
                send(Update::Friends(views(st)));
            }
        }
    }
}

pub(super) async fn pipeline_stopped(st: &mut State, send: &impl Fn(Update)) {
    let Some((handle, _)) = st.pipeline.take() else { return };
    if let Ok(PipelineStop::Unauthorized) = handle.await {
        session_expired(st, send).await;
    }
}
