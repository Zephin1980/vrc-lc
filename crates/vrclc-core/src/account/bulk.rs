//! Jobs that make many requests (loading profiles or mutual-friend counts for a whole list,
//! bulk unfriend) run as background tasks, so the account loop stays free for clicks.
//! They share the API client and its pacing with everything else, so each other request
//! waits for at most one of theirs. One job of each kind runs at a time; asking again while
//! it runs just says so.

use std::sync::atomic::{AtomicBool, Ordering};

use super::{Command, State, Update};

static PROFILES: AtomicBool = AtomicBool::new(false);
static MUTUALS: AtomicBool = AtomicBool::new(false);
static UNFRIEND: AtomicBool = AtomicBool::new(false);

/// Clears a job's running flag when the job ends, however it ends.
struct Running(&'static AtomicBool);

impl Running {
    fn start(flag: &'static AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::SeqCst)).then_some(Self(flag))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Starts `cmd` in the background if it's a long job; otherwise gives it back.
pub(super) fn spawn(st: &State, cmd: Command) -> Result<(), Command> {
    let api = st.api.clone();
    let out = st.out.clone();
    match cmd {
        Command::LoadUserBriefs { user_ids } => {
            let Some(running) = Running::start(&PROFILES) else { return Ok(out.send(Update::Done("Already loading those profiles.".into()))) };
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
            let Some(running) = Running::start(&MUTUALS) else { return Ok(out.send(Update::Done("Already loading mutual friends.".into()))) };
            tokio::spawn(async move {
                let _running = running;
                let total = user_ids.len();
                for (i, id) in user_ids.iter().enumerate() {
                    if let Ok(m) = api.mutual_friends(id).await {
                        out.send(Update::MutualCount { user_id: id.clone(), count: m.len() });
                    }
                    out.send(Update::Progress { what: "Loading mutual friends".into(), done: i + 1, total });
                }
            });
        }
        Command::BulkUnfriend { user_ids } => {
            let Some(running) = Running::start(&UNFRIEND) else { return Ok(out.send(Update::Done("Already unfriending; wait for it to finish.".into()))) };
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
