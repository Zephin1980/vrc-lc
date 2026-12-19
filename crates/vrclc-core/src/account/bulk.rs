//! Jobs that make many requests (loading profiles or mutual-friend counts for a whole list,
//! bulk unfriend) run as background tasks, so the account loop stays free for clicks.
//! They share the API client and its pacing with everything else, so each other request
//! waits for at most one of theirs. One job of each kind runs at a time; asking again while
//! it runs just says so.

use super::loads::InFlight;
use super::{Command, State, Update};

/// Starts `cmd` in the background if it's a long job; otherwise gives it back.
pub(super) fn spawn(st: &State, cmd: Command) -> Result<(), Command> {
    let api = st.api.clone();
    let out = st.out.clone();
    match cmd {
        Command::LoadUserBriefs { user_ids } => {
            let Some(running) = InFlight::start(&st.in_flight, "job: profiles".into()) else { return Ok(out.send(Update::Done("Already loading those profiles.".into()))) };
            tokio::spawn(async move {
                let _running = running;
                let total = user_ids.len();
                for (i, id) in user_ids.iter().enumerate() {
                    if let Ok(u) = api.user(id).await {
                        out.send(Update::UserBrief(Box::new(u)));
                    }
                    if total > 3 {
                        out.send(Update::Progress { what: "Loading profiles".into(), done: i + 1, total });
                    }
                }
            });
        }
        Command::LoadMutualCounts { user_ids } => {
            let Some(running) = InFlight::start(&st.in_flight, "job: mutual friends".into()) else { return Ok(out.send(Update::Done("Already loading mutual friends.".into()))) };
            tokio::spawn(async move {
                let _running = running;
                let total = user_ids.len();
                for (i, id) in user_ids.iter().enumerate() {
                    match api.mutual_friends(id).await {
                        Ok(m) => out.send(Update::MutualCount { user_id: id.clone(), count: m.len() }),
                        // Your own Shared Connections setting is off: every lookup would fail.
                        Err(e) if e.to_string().contains("Opted out") => {
                            out.send(Update::Progress { what: "Loading mutual friends".into(), done: total, total });
                            out.send(Update::Problem("VRChat only shows mutual friends while Shared Connections is on. Turn it on in your own profile's settings, then try again.".into()));
                            return;
                        }
                        Err(_) => {}
                    }
                    out.send(Update::Progress { what: "Loading mutual friends".into(), done: i + 1, total });
                }
            });
        }
        Command::BulkUnfriend { user_ids } => {
            let Some(running) = InFlight::start(&st.in_flight, "job: unfriend".into()) else { return Ok(out.send(Update::Done("Already unfriending; wait for it to finish.".into()))) };
            tokio::spawn(async move {
                let _running = running;
                let total = user_ids.len();
                let mut failed = 0;
                for (i, id) in user_ids.iter().enumerate() {
                    if api.unfriend(id).await.is_err() {
                        failed += 1;
                    }
                    out.send(Update::Progress { what: "Unfriending".into(), done: i + 1, total });
                }
                out.send(Update::Done(if failed == 0 { format!("Removed {total} friends.") } else { format!("Removed {} friends; {failed} couldn't be removed.", total - failed) }));
                out.then(Command::RefreshFriends);
            });
        }
        other => return Err(other),
    }
    Ok(())
}
