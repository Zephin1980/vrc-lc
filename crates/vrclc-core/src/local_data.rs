//! Data kept only in VRC-LC's history file for the pages (UI-PAGE): local favorite groups,
//! the avatars you've worn, notifications seen, and the game log grouped by instance.

use chrono::NaiveDateTime;
use rusqlite::{OptionalExtension, params};

use crate::history::{History, fmt_time, parse_time};

pub type Result<T> = rusqlite::Result<T>;

#[derive(Debug, Clone, PartialEq)]
pub struct LocalGroup {
    pub id: i64,
    /// `friend`, `world` or `avatar`.
    pub kind: String,
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalFavorite {
    pub group_id: i64,
    pub thing_id: String,
    pub name: String,
    pub detail: String,
    pub picture: String,
    pub added: Option<NaiveDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WornAvatar {
    pub avatar_id: String,
    pub name: String,
    pub author: String,
    pub picture: String,
    pub worn_at: Option<NaiveDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredNotification {
    pub id: String,
    pub time: Option<NaiveDateTime>,
    pub kind: String,
    pub sender_id: String,
    pub sender: String,
    pub message: String,
    pub details: serde_json::Value,
    /// `new`, `done` (answered or dismissed).
    pub state: String,
}

/// One line of the game log, with its instance.
#[derive(Debug, Clone, PartialEq)]
pub struct GameLogRow {
    pub instance_id: i64,
    pub location: String,
    pub world_name: String,
    pub joined_at: Option<NaiveDateTime>,
    pub time: Option<NaiveDateTime>,
    /// `player_joined`, `player_left`, `video`, `world`, `join_instance`, `avatar`, `screenshot`.
    pub kind: String,
    pub user_id: String,
    pub name: String,
    pub detail: String,
}

/// How many avatars Local History keeps.
pub const AVATAR_HISTORY: usize = 100;

impl History {
    pub fn local_groups(&self, kind: &str) -> Result<Vec<LocalGroup>> {
        let mut stmt = self.conn.prepare(
            "SELECT g.id, g.kind, g.name, (SELECT COUNT(*) FROM local_favorites f WHERE f.group_id = g.id)
             FROM local_favorite_groups g WHERE g.kind = ?1 ORDER BY g.id",
        )?;
        let rows = stmt.query_map([kind], |r| Ok(LocalGroup { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, count: r.get::<_, i64>(3)? as usize }))?;
        rows.collect()
    }

    pub fn add_local_group(&mut self, kind: &str, name: &str, now: NaiveDateTime) -> Result<i64> {
        self.conn.execute("INSERT INTO local_favorite_groups(kind, name, created) VALUES (?1, ?2, ?3)", params![kind, name, fmt_time(now)])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_local_group(&mut self, id: i64, name: &str) -> Result<()> {
        self.conn.execute("UPDATE local_favorite_groups SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    pub fn delete_local_group(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM local_favorites WHERE group_id = ?1", [id])?;
        self.conn.execute("DELETE FROM local_favorite_groups WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn local_favorites(&self, group_id: i64) -> Result<Vec<LocalFavorite>> {
        let mut stmt = self.conn.prepare("SELECT group_id, thing_id, name, detail, picture, added FROM local_favorites WHERE group_id = ?1 ORDER BY added DESC")?;
        let rows = stmt.query_map([group_id], |r| {
            let added: String = r.get(5)?;
            Ok(LocalFavorite { group_id: r.get(0)?, thing_id: r.get(1)?, name: r.get(2)?, detail: r.get(3)?, picture: r.get(4)?, added: parse_time(&added) })
        })?;
        rows.collect()
    }

    /// Adds (or refreshes) something in a local group.
    pub fn add_local_favorite(&mut self, fav: &LocalFavorite, now: NaiveDateTime) -> Result<()> {
        self.conn.execute(
            "INSERT INTO local_favorites(group_id, thing_id, name, detail, picture, added) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(group_id, thing_id) DO UPDATE SET name = excluded.name, detail = excluded.detail, picture = excluded.picture",
            params![fav.group_id, fav.thing_id, fav.name, fav.detail, fav.picture, fmt_time(now)],
        )?;
        Ok(())
    }

    pub fn remove_local_favorite(&mut self, group_id: i64, thing_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM local_favorites WHERE group_id = ?1 AND thing_id = ?2", params![group_id, thing_id])?;
        Ok(())
    }

    /// Local groups that hold this thing.
    pub fn local_groups_with(&self, thing_id: &str) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT group_id FROM local_favorites WHERE thing_id = ?1")?;
        let rows = stmt.query_map([thing_id], |r| r.get(0))?;
        rows.collect()
    }

    /// Remembers that you wore an avatar; keeps the newest [`AVATAR_HISTORY`].
    pub fn record_worn_avatar(&mut self, a: &WornAvatar, now: NaiveDateTime) -> Result<()> {
        self.conn.execute(
            "INSERT INTO avatar_history(avatar_id, name, author, picture, worn_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(avatar_id) DO UPDATE SET name = excluded.name, author = excluded.author, picture = excluded.picture, worn_at = excluded.worn_at",
            params![a.avatar_id, a.name, a.author, a.picture, fmt_time(now)],
        )?;
        self.conn.execute(
            "DELETE FROM avatar_history WHERE avatar_id NOT IN (SELECT avatar_id FROM avatar_history ORDER BY worn_at DESC LIMIT ?1)",
            [AVATAR_HISTORY as i64],
        )?;
        Ok(())
    }

    pub fn worn_avatars(&self) -> Result<Vec<WornAvatar>> {
        let mut stmt = self.conn.prepare("SELECT avatar_id, name, author, picture, worn_at FROM avatar_history ORDER BY worn_at DESC")?;
        let rows = stmt.query_map([], |r| {
            let t: String = r.get(4)?;
            Ok(WornAvatar { avatar_id: r.get(0)?, name: r.get(1)?, author: r.get(2)?, picture: r.get(3)?, worn_at: parse_time(&t) })
        })?;
        rows.collect()
    }

    /// Keeps a notification; an existing one keeps its state.
    pub fn store_notification(&mut self, n: &StoredNotification) -> Result<()> {
        self.conn.execute(
            "INSERT INTO notifications(id, time, kind, sender_id, sender, message, details) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET message = excluded.message, details = excluded.details",
            params![
                n.id,
                n.time.map(fmt_time).unwrap_or_default(),
                n.kind,
                n.sender_id,
                n.sender,
                n.message,
                n.details.to_string()
            ],
        )?;
        Ok(())
    }

    pub fn set_notification_state(&mut self, id: &str, state: &str) -> Result<()> {
        self.conn.execute("UPDATE notifications SET state = ?2 WHERE id = ?1", params![id, state])?;
        Ok(())
    }

    /// Every stored notification's state (new, read, done, removed), by ID.
    pub fn notification_states(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT id, state FROM notifications")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Marks every new notification read.
    pub fn mark_all_notifications_read(&mut self) -> Result<()> {
        self.conn.execute("UPDATE notifications SET state = 'read' WHERE state = 'new'", [])?;
        Ok(())
    }

    /// Stored notifications, newest first (removed ones left out).
    pub fn notifications(&self, limit: usize) -> Result<Vec<StoredNotification>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, time, kind, sender_id, sender, message, details, state FROM notifications WHERE state != 'removed' ORDER BY time DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| {
            let t: String = r.get(1)?;
            let d: String = r.get(6)?;
            Ok(StoredNotification {
                id: r.get(0)?,
                time: parse_time(&t),
                kind: r.get(2)?,
                sender_id: r.get(3)?,
                sender: r.get(4)?,
                message: r.get(5)?,
                details: serde_json::from_str(&d).unwrap_or(serde_json::Value::Null),
                state: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    /// The game log after `since`, newest instance first, with each event's instance.
    pub fn game_log(&self, since: NaiveDateTime, limit: usize) -> Result<Vec<GameLogRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id, i.location, COALESCE(i.world_name, ''), i.joined_at, f.time, f.kind, COALESCE(f.user_id, ''), COALESCE(f.name, ''), COALESCE(f.detail, '')
             FROM feed f JOIN instances i ON i.id = f.instance_id
             WHERE f.time >= ?1 AND f.kind IN ('player_joined', 'player_left', 'video')
             ORDER BY i.joined_at DESC, f.time DESC, f.id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fmt_time(since), limit as i64], |r| {
            let joined: String = r.get(3)?;
            let time: String = r.get(4)?;
            Ok(GameLogRow {
                instance_id: r.get(0)?,
                location: r.get(1)?,
                world_name: r.get(2)?,
                joined_at: parse_time(&joined),
                time: parse_time(&time),
                kind: r.get(5)?,
                user_id: r.get(6)?,
                name: r.get(7)?,
                detail: r.get(8)?,
            })
        })?;
        rows.collect()
    }

    /// How many times this person was in an instance with you and when last (for tables).
    pub fn friend_stats(&self, user_id: &str) -> Result<(usize, Option<NaiveDateTime>, i64)> {
        let (met, last) = self.times_met(user_id)?;
        Ok((met, last, self.minutes_together(user_id)?))
    }

    /// A stored note, if any (shorthand used by tables).
    pub fn note_for(&self, id: &str) -> Result<Option<String>> {
        self.conn.query_row("SELECT note FROM user_notes WHERE user_id = ?1", [id], |r| r.get(0)).optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn local_favorites_round_trip() {
        let mut h = History::open_in_memory().unwrap();
        let g = h.add_local_group("world", "Chill", t("2026-11-01 10:00:00")).unwrap();
        let fav = LocalFavorite { group_id: g, thing_id: "wrld_a".into(), name: "Cabin".into(), detail: "by X".into(), picture: String::new(), added: None };
        h.add_local_favorite(&fav, t("2026-11-01 10:01:00")).unwrap();
        h.add_local_favorite(&fav, t("2026-11-01 10:02:00")).unwrap();
        assert_eq!(h.local_groups("world").unwrap()[0].count, 1);
        assert_eq!(h.local_groups_with("wrld_a").unwrap(), [g]);
        h.remove_local_favorite(g, "wrld_a").unwrap();
        assert!(h.local_favorites(g).unwrap().is_empty());
        h.delete_local_group(g).unwrap();
        assert!(h.local_groups("world").unwrap().is_empty());
    }

    #[test]
    fn avatar_history_keeps_the_newest() {
        let mut h = History::open_in_memory().unwrap();
        for i in 0..(AVATAR_HISTORY + 5) {
            let a = WornAvatar { avatar_id: format!("avtr_{i}"), name: format!("A{i}"), author: String::new(), picture: String::new(), worn_at: None };
            h.record_worn_avatar(&a, t("2026-11-01 10:00:00") + chrono::Duration::minutes(i as i64)).unwrap();
        }
        let worn = h.worn_avatars().unwrap();
        assert_eq!(worn.len(), AVATAR_HISTORY);
        assert_eq!(worn[0].avatar_id, format!("avtr_{}", AVATAR_HISTORY + 4));
    }

    #[test]
    fn notifications_keep_their_state() {
        let mut h = History::open_in_memory().unwrap();
        let n = StoredNotification {
            id: "not_1".into(),
            time: Some(t("2026-11-01 10:00:00")),
            kind: "invite".into(),
            sender_id: "usr_a".into(),
            sender: "Ann".into(),
            message: String::new(),
            details: serde_json::json!({ "worldName": "Cabin" }),
            state: "new".into(),
        };
        h.store_notification(&n).unwrap();
        h.set_notification_state("not_1", "done").unwrap();
        h.store_notification(&n).unwrap();
        let all = h.notifications(10).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].state, "done");
        assert_eq!(all[0].details["worldName"], "Cabin");
        h.set_notification_state("not_1", "removed").unwrap();
        assert!(h.notifications(10).unwrap().is_empty());
    }

    #[test]
    fn mark_all_read_leaves_answered_ones() {
        let mut h = History::open_in_memory().unwrap();
        let n = |id: &str| StoredNotification { id: id.into(), time: Some(t("2026-11-01 10:00:00")), kind: "invite".into(), state: "new".into(), ..notification_stub() };
        h.store_notification(&n("a")).unwrap();
        h.store_notification(&n("b")).unwrap();
        h.set_notification_state("b", "done").unwrap();
        h.mark_all_notifications_read().unwrap();
        let states = h.notification_states().unwrap();
        assert_eq!(states["a"], "read");
        assert_eq!(states["b"], "done");
    }

    fn notification_stub() -> StoredNotification {
        StoredNotification { id: String::new(), time: None, kind: String::new(), sender_id: String::new(), sender: String::new(), message: String::new(), details: serde_json::Value::Null, state: String::new() }
    }
}
