//! Friend data in the history database: the friendship log (adds, removals, renames,
//! trust-rank changes) and the activity feed.

use chrono::NaiveDateTime;
use rusqlite::{OptionalExtension, params};

use crate::friends::FriendChange;
use crate::history::{History, Result, fmt_time, parse_time};

/// One friend as a snapshot records them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendSnapshot {
    pub user_id: String,
    pub display_name: String,
    pub trust_rank: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FriendLogKind {
    Added,
    Removed,
    Renamed { from: String, to: String },
    TrustChanged { from: String, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendLogEntry {
    /// The row's ID (0 before it's stored).
    pub id: i64,
    pub time: NaiveDateTime,
    pub user_id: String,
    /// The friend's name as last known.
    pub display_name: String,
    pub kind: FriendLogKind,
}

impl History {
    /// Compares a full friends list with the last one and logs what changed. The very first
    /// snapshot only records the list: everyone already a friend isn't "added" today.
    pub fn record_friend_snapshot(&mut self, time: NaiveDateTime, friends: &[FriendSnapshot]) -> Result<Vec<FriendLogEntry>> {
        let t = fmt_time(time);
        let tx = self.conn.transaction()?;
        let first_snapshot: bool = tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM friends)", [], |r| r.get(0))?;
        let mut log = Vec::new();
        let mut push = |tx: &rusqlite::Transaction<'_>, user_id: &str, name: &str, kind: FriendLogKind| -> Result<()> {
            let (k, old, new) = match &kind {
                FriendLogKind::Added => ("added", None, None),
                FriendLogKind::Removed => ("removed", None, None),
                FriendLogKind::Renamed { from, to } => ("renamed", Some(from.as_str()), Some(to.as_str())),
                FriendLogKind::TrustChanged { from, to } => ("trust", Some(from.as_str()), Some(to.as_str())),
            };
            tx.execute("INSERT INTO friend_log(time, user_id, kind, old, new) VALUES (?1, ?2, ?3, ?4, ?5)", params![t, user_id, k, old, new])?;
            log.push(FriendLogEntry { id: 0, time, user_id: user_id.to_string(), display_name: name.to_string(), kind });
            Ok(())
        };

        for f in friends {
            let known: Option<(String, String, Option<String>)> = tx
                .query_row(
                    "SELECT display_name, trust_rank, removed_at FROM friends WHERE user_id = ?1",
                    [&f.user_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match known {
                None => {
                    tx.execute(
                        "INSERT INTO friends(user_id, display_name, trust_rank, first_seen) VALUES (?1, ?2, ?3, ?4)",
                        params![f.user_id, f.display_name, f.trust_rank, t],
                    )?;
                    if !first_snapshot {
                        push(&tx, &f.user_id, &f.display_name, FriendLogKind::Added)?;
                    }
                }
                Some((name, trust, removed_at)) => {
                    if removed_at.is_some() {
                        push(&tx, &f.user_id, &f.display_name, FriendLogKind::Added)?;
                    }
                    if name != f.display_name {
                        push(&tx, &f.user_id, &f.display_name, FriendLogKind::Renamed { from: name, to: f.display_name.clone() })?;
                    }
                    if trust != f.trust_rank {
                        push(&tx, &f.user_id, &f.display_name, FriendLogKind::TrustChanged { from: trust, to: f.trust_rank.clone() })?;
                    }
                    tx.execute(
                        "UPDATE friends SET display_name = ?2, trust_rank = ?3, removed_at = NULL WHERE user_id = ?1",
                        params![f.user_id, f.display_name, f.trust_rank],
                    )?;
                }
            }
        }

        // Anyone listed before but missing now has been unfriended.
        let current: std::collections::HashSet<&str> = friends.iter().map(|f| f.user_id.as_str()).collect();
        let gone: Vec<(String, String)> = {
            let mut stmt = tx.prepare("SELECT user_id, display_name FROM friends WHERE removed_at IS NULL")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.filter_map(|r| r.ok()).filter(|(id, _)| !current.contains(id.as_str())).collect()
        };
        for (id, name) in gone {
            tx.execute("UPDATE friends SET removed_at = ?2 WHERE user_id = ?1", params![id, t])?;
            push(&tx, &id, &name, FriendLogKind::Removed)?;
        }
        tx.commit()?;
        Ok(log)
    }

    /// The friendship log, newest first.
    pub fn friend_log(&self, limit: usize) -> Result<Vec<FriendLogEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT l.time, l.user_id, COALESCE(f.display_name, l.user_id), l.kind, l.old, l.new, l.id
             FROM friend_log l LEFT JOIN friends f ON f.user_id = l.user_id
             ORDER BY l.time DESC, l.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| {
            let time: String = r.get(0)?;
            let kind: String = r.get(3)?;
            let old: Option<String> = r.get(4)?;
            let new: Option<String> = r.get(5)?;
            let kind = match kind.as_str() {
                "added" => Some(FriendLogKind::Added),
                "removed" => Some(FriendLogKind::Removed),
                "renamed" => Some(FriendLogKind::Renamed { from: old.unwrap_or_default(), to: new.unwrap_or_default() }),
                "trust" => Some(FriendLogKind::TrustChanged { from: old.unwrap_or_default(), to: new.unwrap_or_default() }),
                _ => None,
            };
            Ok(kind.zip(parse_time(&time)).map(|(kind, time)| FriendLogEntry { id: r.get(6).unwrap_or_default(), time, user_id: r.get(1).unwrap_or_default(), display_name: r.get(2).unwrap_or_default(), kind }))
        })?;
        rows.filter_map(|r| r.transpose()).collect()
    }

    /// Deletes one Friend Log row (only from VRC-LC's history).
    pub fn delete_friend_log(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM friend_log WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn record_friend_change(&mut self, time: NaiveDateTime, change: &FriendChange) -> Result<()> {
        let (kind, user_id, name, location, status, detail) = match change {
            FriendChange::CameOnline { user_id, name, location } => ("online", user_id, name, Some(location.as_str()), None, None),
            FriendChange::WentOffline { user_id, name } => ("offline", user_id, name, None, None, None),
            FriendChange::Moved { user_id, name, location } => ("moved", user_id, name, Some(location.as_str()), None, None),
            FriendChange::StatusChanged { user_id, name, status, description } => ("status", user_id, name, None, Some(status.as_str()), Some(description.as_str())),
            FriendChange::Added { user_id, name } => ("added", user_id, name, None, None, None),
            FriendChange::Removed { user_id, name } => ("removed", user_id, name, None, None, None),
            FriendChange::AvatarChanged { user_id, name, picture } => ("avatar", user_id, name, None, None, Some(picture.as_str())),
            FriendChange::BioChanged { user_id, name, bio } => ("bio", user_id, name, None, None, Some(bio.as_str())),
        };
        self.conn.execute(
            "INSERT INTO friend_feed(time, user_id, name, kind, location, status, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![fmt_time(time), user_id, name, kind, location, status, detail],
        )?;
        Ok(())
    }

    /// The friends activity feed, newest first.
    pub fn recent_friend_feed(&self, limit: usize) -> Result<Vec<(NaiveDateTime, FriendChange)>> {
        let mut stmt = self.conn.prepare(
            "SELECT time, user_id, name, kind, location, status, detail FROM friend_feed ORDER BY time DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| {
            let time: String = r.get(0)?;
            let user_id: String = r.get(1)?;
            let name: String = r.get(2)?;
            let kind: String = r.get(3)?;
            let location: Option<String> = r.get(4)?;
            let status: Option<String> = r.get(5)?;
            let detail: Option<String> = r.get(6)?;
            let change = match kind.as_str() {
                "online" => Some(FriendChange::CameOnline { user_id, name, location: location.unwrap_or_default() }),
                "offline" => Some(FriendChange::WentOffline { user_id, name }),
                "moved" => Some(FriendChange::Moved { user_id, name, location: location.unwrap_or_default() }),
                "status" => Some(FriendChange::StatusChanged { user_id, name, status: status.unwrap_or_default(), description: detail.unwrap_or_default() }),
                "added" => Some(FriendChange::Added { user_id, name }),
                "removed" => Some(FriendChange::Removed { user_id, name }),
                "avatar" => Some(FriendChange::AvatarChanged { user_id, name, picture: detail.unwrap_or_default() }),
                "bio" => Some(FriendChange::BioChanged { user_id, name, bio: detail.unwrap_or_default() }),
                _ => None,
            };
            Ok(parse_time(&time).zip(change))
        })?;
        rows.filter_map(|r| r.transpose()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    fn snap(id: &str, name: &str, trust: &str) -> FriendSnapshot {
        FriendSnapshot { user_id: id.into(), display_name: name.into(), trust_rank: trust.into() }
    }

    #[test]
    fn friendship_log() {
        let mut h = History::open_in_memory().unwrap();
        let first = h.record_friend_snapshot(t("2026-11-01 10:00:00"), &[snap("usr_a", "Ann", "User"), snap("usr_b", "Bo", "New User")]).unwrap();
        assert!(first.is_empty(), "the first snapshot is the baseline");

        let changes = h
            .record_friend_snapshot(t("2026-11-02 10:00:00"), &[snap("usr_a", "Annie", "Known User"), snap("usr_c", "Cy", "User")])
            .unwrap();
        let kinds: Vec<_> = changes.iter().map(|c| (c.user_id.as_str(), c.kind.clone())).collect();
        assert_eq!(
            kinds,
            [
                ("usr_a", FriendLogKind::Renamed { from: "Ann".into(), to: "Annie".into() }),
                ("usr_a", FriendLogKind::TrustChanged { from: "User".into(), to: "Known User".into() }),
                ("usr_c", FriendLogKind::Added),
                ("usr_b", FriendLogKind::Removed),
            ]
        );

        // Bo comes back.
        let back = h.record_friend_snapshot(t("2026-11-03 10:00:00"), &[snap("usr_a", "Annie", "Known User"), snap("usr_b", "Bo", "New User"), snap("usr_c", "Cy", "User")]).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].kind, FriendLogKind::Added);

        let log = h.friend_log(10).unwrap();
        assert_eq!(log.len(), 5);
        assert_eq!(log[0].display_name, "Bo");
    }

    #[test]
    fn friend_feed_round_trip() {
        let mut h = History::open_in_memory().unwrap();
        let online = FriendChange::CameOnline { user_id: "usr_a".into(), name: "Ann".into(), location: "wrld_x:1".into() };
        let status = FriendChange::StatusChanged { user_id: "usr_a".into(), name: "Ann".into(), status: "busy".into(), description: "".into() };
        h.record_friend_change(t("2026-11-04 21:00:00"), &online).unwrap();
        h.record_friend_change(t("2026-11-04 21:05:00"), &status).unwrap();
        let feed = h.recent_friend_feed(10).unwrap();
        assert_eq!(feed, vec![(t("2026-11-04 21:05:00"), status), (t("2026-11-04 21:00:00"), online)]);
    }
}
