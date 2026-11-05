//! Replays log events into "where am I and who is here".

use chrono::NaiveDateTime;

use crate::location::Location;
use crate::log::{Event, TimedEvent};

#[derive(Debug, Clone, PartialEq)]
pub struct Player {
    pub user_id: String,
    pub name: String,
    pub joined_at: NaiveDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub location: Location,
    pub world_name: Option<String>,
    pub joined_at: NaiveDateTime,
    /// Set when the local player moved on, or the log ended.
    pub left_at: Option<NaiveDateTime>,
    /// Players currently in the instance, in join order. Includes the local player.
    pub players: Vec<Player>,
}

/// Everything learned from one or more log files.
#[derive(Debug, Default, Clone)]
pub struct Session {
    /// Instances visited, oldest first.
    pub instances: Vec<Instance>,
    last_event_at: Option<NaiveDateTime>,
    /// A world name seen before the join line it belongs to.
    pending_world_name: Option<String>,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// The instance the local player is in, if the log says they are in one.
    pub fn current(&self) -> Option<&Instance> {
        self.instances.last().filter(|i| i.left_at.is_none())
    }

    pub fn apply(&mut self, ev: &TimedEvent) {
        self.last_event_at = Some(ev.time);
        match &ev.event {
            Event::JoiningInstance(location) => {
                self.close_current(ev.time);
                self.instances.push(Instance {
                    location: location.clone(),
                    world_name: self.pending_world_name.take(),
                    joined_at: ev.time,
                    left_at: None,
                    players: Vec::new(),
                });
            }
            Event::EnteredWorld { name } => match self.current_mut() {
                // The name arrived after the join line.
                Some(inst) if inst.world_name.is_none() => inst.world_name = Some(name.clone()),
                // A repeat of the current world's name.
                Some(inst) if inst.world_name.as_ref() == Some(name) => {}
                // The name of the next world, before its join line.
                _ => self.pending_world_name = Some(name.clone()),
            },
            Event::PlayerJoined { name, user_id } => {
                if let Some(inst) = self.current_mut() {
                    if !inst.players.iter().any(|p| &p.user_id == user_id) {
                        inst.players.push(Player {
                            user_id: user_id.clone(),
                            name: name.clone(),
                            joined_at: ev.time,
                        });
                    }
                }
            }
            Event::PlayerLeft { user_id, .. } => {
                if let Some(inst) = self.current_mut() {
                    inst.players.retain(|p| &p.user_id != user_id);
                }
            }
            Event::AvatarChanged { .. } => {}
        }
    }

    /// Call when a log file ends (VRChat closed or restarted): the open instance is over.
    pub fn end_of_log(&mut self) {
        if let Some(time) = self.last_event_at {
            self.close_current(time);
        }
    }

    fn close_current(&mut self, time: NaiveDateTime) {
        if let Some(inst) = self.instances.last_mut() {
            inst.left_at.get_or_insert(time);
        }
    }

    fn current_mut(&mut self) -> Option<&mut Instance> {
        self.instances.last_mut().filter(|i| i.left_at.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::parse_line;

    fn replay(lines: &[&str]) -> Session {
        let mut s = Session::new();
        for ev in lines.iter().filter_map(|l| parse_line(l)) {
            s.apply(&ev);
        }
        s
    }

    #[test]
    fn tracks_world_and_players() {
        let s = replay(&[
            "2026.11.03 09:29:28 Debug      -  [Behaviour] Entering Room: Test World",
            "2026.11.03 09:29:28 Debug      -  [Behaviour] Joining wrld_a:1~private(usr_me)~region(us)",
            "2026.11.03 09:29:28 Debug      -  [Behaviour] Joining or Creating Room: Test World",
            "2026.11.03 09:29:39 Debug      -  [Behaviour] OnPlayerJoined Me (usr_me)",
            "2026.11.03 09:30:00 Debug      -  [Behaviour] OnPlayerJoined Friend (usr_friend)",
            "2026.11.03 09:30:00 Debug      -  [Behaviour] OnPlayerJoined Friend (usr_friend)",
            "2026.11.03 09:35:00 Debug      -  [Behaviour] OnPlayerLeft Friend (usr_friend)",
        ]);
        let cur = s.current().unwrap();
        // "Entering Room" came just before "Joining", as in a real log.
        assert_eq!(cur.world_name.as_deref(), Some("Test World"));
        assert_eq!(cur.players.len(), 1);
        assert_eq!(cur.players[0].name, "Me");
    }

    #[test]
    fn moving_instances_closes_the_old_one() {
        let mut s = replay(&[
            "2026.11.03 09:00:00 Debug      -  [Behaviour] Joining wrld_a:1",
            "2026.11.03 09:00:01 Debug      -  [Behaviour] Entering Room: First",
            "2026.11.03 10:00:00 Debug      -  [Behaviour] Joining wrld_b:2~hidden(usr_x)",
            "2026.11.03 10:00:01 Debug      -  [Behaviour] Entering Room: Second",
        ]);
        assert_eq!(s.instances.len(), 2);
        assert_eq!(s.instances[0].world_name.as_deref(), Some("First"));
        assert!(s.instances[0].left_at.is_some());
        assert_eq!(s.current().unwrap().world_name.as_deref(), Some("Second"));
        s.end_of_log();
        assert!(s.current().is_none());
    }
}
