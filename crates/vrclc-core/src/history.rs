//! The history database: every instance visited, who was there, and the game-log feed.
//!
//! VRChat deletes its own logs after a short time, so VRC-LC copies what matters into
//! SQLite (`$XDG_DATA_HOME/vrc-lc/history.sqlite3`). Each log file is imported once, from
//! where the last import stopped, so reopening the app never duplicates anything.
//!
//! This is the single place where log events become state; the UI reads from here.

use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::location::Location;
use crate::log::{Event, TimedEvent};

pub type Result<T> = rusqlite::Result<T>;

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

pub(crate) fn fmt_time(t: NaiveDateTime) -> String {
    t.format(TIME_FORMAT).to_string()
}

pub(crate) fn parse_time(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, TIME_FORMAT).ok()
}

/// One visit to an instance.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceVisit {
    pub id: i64,
    pub location: Location,
    pub world_name: Option<String>,
    pub joined_at: NaiveDateTime,
    pub left_at: Option<NaiveDateTime>,
}

/// One player's time in an instance.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerVisit {
    pub user_id: String,
    pub name: String,
    pub joined_at: NaiveDateTime,
    pub left_at: Option<NaiveDateTime>,
}

/// One row of the game-log feed.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedEvent {
    pub time: NaiveDateTime,
    pub event: Event,
}

pub struct History {
    pub(crate) conn: Connection,
}

impl History {
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        Some(base.join("vrc-lc/history.sqlite3"))
    }

    pub fn open(path: &Path) -> Result<History> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<History> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<History> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(
                r#"
                CREATE TABLE log_files (
                    path               TEXT PRIMARY KEY,
                    imported_offset    INTEGER NOT NULL DEFAULT 0,
                    pending_world_name TEXT,
                    ended              INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE instances (
                    id            INTEGER PRIMARY KEY,
                    log_file      TEXT NOT NULL REFERENCES log_files(path),
                    location      TEXT NOT NULL,
                    world_id      TEXT NOT NULL,
                    instance_name TEXT NOT NULL,
                    access        TEXT NOT NULL,
                    owner_id      TEXT,
                    region        TEXT,
                    world_name    TEXT,
                    joined_at     TEXT NOT NULL,
                    left_at       TEXT
                );
                CREATE INDEX instances_by_time ON instances(joined_at);
                CREATE INDEX instances_by_world ON instances(world_id);
                CREATE TABLE player_visits (
                    id          INTEGER PRIMARY KEY,
                    instance_id INTEGER NOT NULL REFERENCES instances(id),
                    user_id     TEXT NOT NULL,
                    name        TEXT NOT NULL,
                    joined_at   TEXT NOT NULL,
                    left_at     TEXT
                );
                CREATE INDEX player_visits_by_user ON player_visits(user_id);
                CREATE INDEX player_visits_by_instance ON player_visits(instance_id);
                CREATE TABLE feed (
                    id          INTEGER PRIMARY KEY,
                    time        TEXT NOT NULL,
                    kind        TEXT NOT NULL,
                    instance_id INTEGER REFERENCES instances(id),
                    user_id     TEXT,
                    name        TEXT,
                    detail      TEXT
                );
                CREATE INDEX feed_by_time ON feed(time);
                PRAGMA user_version = 1;
                "#,
            )?;
        }
        if version < 2 {
            conn.execute_batch(
                r#"
                -- The friends list as last seen, to notice adds, removals and renames.
                CREATE TABLE friends (
                    user_id      TEXT PRIMARY KEY,
                    display_name TEXT NOT NULL,
                    trust_rank   TEXT NOT NULL,
                    first_seen   TEXT NOT NULL,
                    removed_at   TEXT
                );
                -- Friendship history: added, removed, renamed, trust rank changed.
                CREATE TABLE friend_log (
                    id      INTEGER PRIMARY KEY,
                    time    TEXT NOT NULL,
                    user_id TEXT NOT NULL,
                    kind    TEXT NOT NULL,
                    old     TEXT,
                    new     TEXT
                );
                CREATE INDEX friend_log_by_user ON friend_log(user_id);
                -- Live activity: online, offline, moved, status changed.
                CREATE TABLE friend_feed (
                    id       INTEGER PRIMARY KEY,
                    time     TEXT NOT NULL,
                    user_id  TEXT NOT NULL,
                    name     TEXT NOT NULL,
                    kind     TEXT NOT NULL,
                    location TEXT,
                    status   TEXT,
                    detail   TEXT
                );
                CREATE INDEX friend_feed_by_time ON friend_feed(time);
                CREATE INDEX friend_feed_by_user ON friend_feed(user_id);
                PRAGMA user_version = 2;
                "#,
            )?;
        }
        if version < 3 {
            conn.execute_batch(
                r#"
                -- Private notes about people, kept only on this computer.
                CREATE TABLE user_notes (
                    user_id    TEXT PRIMARY KEY,
                    note       TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                PRAGMA user_version = 3;
                "#,
            )?;
        }
        if version < 4 {
            // Versions before 4 ended an instance whenever anyone left it.
            forget_logs_on_disk(&conn)?;
            conn.pragma_update(None, "user_version", 4)?;
        }
        if version < 5 {
            conn.execute_batch(
                r#"
                CREATE TABLE screenshots (
                    windows_path TEXT PRIMARY KEY,
                    taken_at     TEXT NOT NULL,
                    instance_id  INTEGER REFERENCES instances(id),
                    real_path    TEXT,
                    world_name   TEXT,
                    -- JSON list of {id, name} for everyone there at the time
                    players      TEXT NOT NULL DEFAULT '[]',
                    -- pending, done, missing, failed, or removed (taken off the list)
                    state        TEXT NOT NULL DEFAULT 'pending',
                    attempts     INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX screenshots_by_time ON screenshots(taken_at);
                "#,
            )?;
            // Screenshot lines weren't read before; read logs still on disk again.
            forget_logs_on_disk(&conn)?;
            conn.pragma_update(None, "user_version", 5)?;
        }
        if version < 6 {
            conn.execute_batch(
                r#"
                -- Favorites kept only in VRC-LC (UI-PAGE-FAV-02).
                CREATE TABLE IF NOT EXISTS local_favorite_groups (
                    id      INTEGER PRIMARY KEY,
                    kind    TEXT NOT NULL,      -- friend, world, avatar
                    name    TEXT NOT NULL,
                    created TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS local_favorites (
                    group_id INTEGER NOT NULL REFERENCES local_favorite_groups(id) ON DELETE CASCADE,
                    thing_id TEXT NOT NULL,
                    name     TEXT NOT NULL,
                    detail   TEXT NOT NULL DEFAULT '',
                    picture  TEXT NOT NULL DEFAULT '',
                    added    TEXT NOT NULL,
                    PRIMARY KEY (group_id, thing_id)
                );
                -- Avatars you've worn, newest last.
                CREATE TABLE IF NOT EXISTS avatar_history (
                    avatar_id TEXT PRIMARY KEY,
                    name      TEXT NOT NULL,
                    author    TEXT NOT NULL DEFAULT '',
                    picture   TEXT NOT NULL DEFAULT '',
                    worn_at   TEXT NOT NULL
                );
                -- Notifications seen, so the Notifications page keeps them (UI-PAGE-NOTIFY-01).
                CREATE TABLE IF NOT EXISTS notifications (
                    id        TEXT PRIMARY KEY,
                    time      TEXT NOT NULL,
                    kind      TEXT NOT NULL,
                    sender_id TEXT NOT NULL DEFAULT '',
                    sender    TEXT NOT NULL DEFAULT '',
                    message   TEXT NOT NULL DEFAULT '',
                    details   TEXT NOT NULL DEFAULT '{}',
                    state     TEXT NOT NULL DEFAULT 'new'  -- new, read, done, removed
                );
                CREATE INDEX IF NOT EXISTS notifications_by_time ON notifications(time);
                "#,
            )?;
            conn.pragma_update(None, "user_version", 6)?;
        }
        Ok(History { conn })
    }

    /// How many bytes of `log_file` are already imported.
    pub fn imported_offset(&self, log_file: &str) -> Result<u64> {
        let off: Option<i64> = self
            .conn
            .query_row("SELECT imported_offset FROM log_files WHERE path = ?1", [log_file], |r| r.get(0))
            .optional()?;
        Ok(off.unwrap_or(0) as u64)
    }

    /// Records events read from `log_file`, which now has `end_offset` bytes imported.
    /// All-or-nothing: on error, nothing is stored and the offset doesn't move.
    pub fn record(&mut self, log_file: &str, end_offset: u64, events: &[TimedEvent]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT OR IGNORE INTO log_files(path) VALUES (?1)", [log_file])?;
        for ev in events {
            apply(&tx, log_file, ev)?;
        }
        tx.execute("UPDATE log_files SET imported_offset = ?2 WHERE path = ?1", params![log_file, end_offset as i64])?;
        tx.commit()
    }

    /// Marks a log file as finished (VRChat closed or restarted): its open instance and
    /// player visits end at the time of the last thing that happened in it.
    pub fn end_log(&mut self, log_file: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let last: Option<String> = tx
            .query_row(
                "SELECT MAX(t) FROM (
                    SELECT MAX(joined_at) AS t FROM instances WHERE log_file = ?1
                    UNION ALL
                    SELECT MAX(pv.joined_at) FROM player_visits pv JOIN instances i ON i.id = pv.instance_id WHERE i.log_file = ?1
                    UNION ALL
                    SELECT MAX(f.time) FROM feed f JOIN instances i ON i.id = f.instance_id WHERE i.log_file = ?1
                )",
                [log_file],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(last) = last {
            if let Some(id) = open_instance(&tx, log_file)? {
                close_instance(&tx, id, &last)?;
            }
        }
        tx.execute("UPDATE log_files SET ended = 1 WHERE path = ?1", [log_file])?;
        tx.commit()
    }

    pub fn is_ended(&self, log_file: &str) -> Result<bool> {
        let ended: Option<bool> =
            self.conn.query_row("SELECT ended FROM log_files WHERE path = ?1", [log_file], |r| r.get(0)).optional()?;
        Ok(ended.unwrap_or(false))
    }

    /// The instance the player is in according to `log_file`, if one is still open.
    pub fn current_instance(&self, log_file: &str) -> Result<Option<InstanceVisit>> {
        self.conn
            .query_row(
                &format!("{INSTANCE_SELECT} WHERE log_file = ?1 AND left_at IS NULL ORDER BY id DESC LIMIT 1"),
                [log_file],
                instance_from_row,
            )
            .optional()
            .map(Option::flatten)
    }

    /// Instances visited, newest first.
    pub fn recent_instances(&self, limit: usize) -> Result<Vec<InstanceVisit>> {
        let mut stmt = self.conn.prepare(&format!("{INSTANCE_SELECT} ORDER BY joined_at DESC, id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], instance_from_row)?;
        rows.filter_map(|r| r.transpose()).collect()
    }

    /// Players in an instance. With `only_present`, just those who haven't left.
    pub fn players(&self, instance_id: i64, only_present: bool) -> Result<Vec<PlayerVisit>> {
        let sql = if only_present {
            "SELECT user_id, name, joined_at, left_at FROM player_visits WHERE instance_id = ?1 AND left_at IS NULL ORDER BY joined_at, id"
        } else {
            "SELECT user_id, name, joined_at, left_at FROM player_visits WHERE instance_id = ?1 ORDER BY joined_at, id"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([instance_id], |r| {
            let joined: String = r.get(2)?;
            let left: Option<String> = r.get(3)?;
            Ok(PlayerVisit {
                user_id: r.get(0)?,
                name: r.get(1)?,
                joined_at: parse_time(&joined).unwrap_or_default(),
                left_at: left.as_deref().and_then(parse_time),
            })
        })?;
        rows.collect()
    }

    /// The game-log feed, newest first.
    /// The last video started in an instance, if any.
    pub fn last_video(&self, instance_id: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT detail FROM feed WHERE kind = 'video' AND instance_id = ?1 ORDER BY time DESC, id DESC LIMIT 1",
                [instance_id],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn recent_feed(&self, limit: usize) -> Result<Vec<FeedEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.time, f.kind, f.user_id, f.name, f.detail, i.location
             FROM feed f LEFT JOIN instances i ON i.id = f.instance_id
             ORDER BY f.time DESC, f.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| {
            let time: String = r.get(0)?;
            let kind: String = r.get(1)?;
            let user_id: Option<String> = r.get(2)?;
            let name: Option<String> = r.get(3)?;
            let detail: Option<String> = r.get(4)?;
            let location: Option<String> = r.get(5)?;
            let event = match kind.as_str() {
                "join_instance" => location.as_deref().and_then(Location::parse).map(Event::JoiningInstance),
                "world" => detail.map(|name| Event::EnteredWorld { name }),
                "player_joined" => Some(Event::PlayerJoined { name: name.unwrap_or_default(), user_id: user_id.unwrap_or_default() }),
                "player_left" => Some(Event::PlayerLeft { name: name.unwrap_or_default(), user_id: user_id.unwrap_or_default() }),
                "avatar" => Some(Event::AvatarChanged { player: name.unwrap_or_default(), avatar: detail.unwrap_or_default() }),
                "screenshot" => detail.map(|windows_path| Event::Screenshot { windows_path }),
                "video" => detail.map(|url| Event::VideoPlay { url }),
                _ => None,
            };
            Ok(event.zip(parse_time(&time)).map(|(event, time)| FeedEvent { time, event }))
        })?;
        rows.filter_map(|r| r.transpose()).collect()
    }
}

/// Forgets what was imported from logs that are still on disk so they are read again;
/// logs VRChat already deleted keep their rows as they are.
fn forget_logs_on_disk(conn: &Connection) -> Result<()> {
    let paths: Vec<String> = {
        let mut stmt = conn.prepare("SELECT path FROM log_files")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.filter_map(|r| r.ok()).collect()
    };
    let has_screenshots: bool =
        conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'screenshots')", [], |r| r.get(0))?;
    for path in paths.iter().filter(|p| Path::new(p).exists()) {
        let ids = "SELECT id FROM instances WHERE log_file = ?1";
        conn.execute(&format!("DELETE FROM feed WHERE instance_id IN ({ids})"), [path])?;
        conn.execute(&format!("DELETE FROM player_visits WHERE instance_id IN ({ids})"), [path])?;
        if has_screenshots {
            // Keep what was already written into the pictures; only unlink the instance.
            conn.execute(&format!("UPDATE screenshots SET instance_id = NULL WHERE instance_id IN ({ids})"), [path])?;
        }
        conn.execute("DELETE FROM instances WHERE log_file = ?1", [path])?;
        conn.execute("DELETE FROM log_files WHERE path = ?1", [path])?;
    }
    // World names announced before their join line have no instance row to clean up.
    conn.execute("DELETE FROM feed WHERE instance_id IS NULL AND kind = 'world'", [])?;
    Ok(())
}

/// A screenshot waiting for its metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingScreenshot {
    pub windows_path: String,
    pub taken_at: NaiveDateTime,
    pub info: crate::screenshots::ScreenshotInfo,
    pub attempts: u32,
}

/// A screenshot for the browser.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenshotRow {
    pub path: String,
    pub taken_at: NaiveDateTime,
    pub world_name: String,
    pub players: Vec<String>,
}

impl History {
    /// Screenshots not yet annotated, oldest first, with what to write into each.
    pub fn pending_screenshots(&self) -> Result<Vec<PendingScreenshot>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.windows_path, s.taken_at, s.attempts, i.world_id, i.world_name, i.location, s.instance_id
             FROM screenshots s LEFT JOIN instances i ON i.id = s.instance_id
             WHERE s.state = 'pending' ORDER BY s.taken_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (windows_path, taken, attempts, world_id, world_name, location, instance_id) = row?;
            let Some(taken_at) = parse_time(&taken) else { continue };
            let mut players = Vec::new();
            if let Some(id) = instance_id {
                let mut p = self.conn.prepare(
                    "SELECT user_id, name FROM player_visits
                     WHERE instance_id = ?1 AND joined_at <= ?2 AND (left_at IS NULL OR left_at >= ?2)
                     ORDER BY joined_at, id",
                )?;
                let list = p.query_map(params![id, taken], |r| {
                    Ok(crate::screenshots::ScreenshotPlayer { id: r.get(0)?, name: r.get(1)? })
                })?;
                players = list.collect::<Result<_>>()?;
            }
            out.push(PendingScreenshot {
                windows_path,
                taken_at,
                attempts,
                info: crate::screenshots::ScreenshotInfo {
                    application: "VRC-LC".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    taken_at: taken,
                    world_id: world_id.unwrap_or_default(),
                    world_name: world_name.unwrap_or_default(),
                    instance: location.unwrap_or_default(),
                    players,
                },
            });
        }
        Ok(out)
    }

    /// Records how annotating a screenshot went: `done`, `missing`, `failed`, or `pending`
    /// to try again later.
    pub fn screenshot_result(&mut self, shot: &PendingScreenshot, real_path: Option<&Path>, state: &str) -> Result<()> {
        let players = serde_json::to_string(&shot.info.players).unwrap_or_else(|_| "[]".into());
        self.conn.execute(
            "UPDATE screenshots SET state = ?2, attempts = attempts + 1, real_path = COALESCE(?3, real_path),
                 world_name = ?4, players = ?5
             WHERE windows_path = ?1",
            params![shot.windows_path, state, real_path.map(|p| p.to_string_lossy().into_owned()), shot.info.world_name, players],
        )?;
        Ok(())
    }

    /// Screenshots newest first, optionally only those whose world or players match `query`.
    pub fn screenshots(&self, query: &str, limit: usize) -> Result<Vec<ScreenshotRow>> {
        let like = format!("%{}%", query.trim().replace('%', "").replace('_', ""));
        let mut stmt = self.conn.prepare(
            "SELECT real_path, taken_at, COALESCE(world_name, ''), players FROM screenshots
             WHERE real_path IS NOT NULL AND state NOT IN ('missing', 'removed')
               AND (?1 = '%%' OR world_name LIKE ?1 OR players LIKE ?1)
             ORDER BY taken_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![like, limit as i64], |r| {
            let taken: String = r.get(1)?;
            let players: String = r.get(3)?;
            let names = serde_json::from_str::<Vec<crate::screenshots::ScreenshotPlayer>>(&players)
                .map(|v| v.into_iter().map(|p| p.name).collect())
                .unwrap_or_default();
            let path: String = r.get(0)?;
            let world_name: String = r.get(2)?;
            Ok(parse_time(&taken).map(|taken_at| ScreenshotRow { path, taken_at, world_name, players: names }))
        })?;
        rows.filter_map(|r| r.transpose()).collect()
    }

    /// Every screenshot VRC-LC knows a file for: (file path, state). Used to match the
    /// folders against what's listed.
    pub fn screenshot_files(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT real_path, state FROM screenshots WHERE real_path IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Lists a picture found in a screenshot folder that the game log never mentioned.
    pub fn add_found_screenshot(&mut self, path: &str, taken_at: NaiveDateTime, world_name: &str, players_json: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO screenshots(windows_path, taken_at, real_path, world_name, players, state) VALUES (?1, ?2, ?1, ?3, ?4, 'done')
             ON CONFLICT(windows_path) DO NOTHING",
            params![path, fmt_time(taken_at), world_name, players_json],
        )?;
        Ok(())
    }

    /// A listed picture turned up somewhere else (moved, or its folder renamed).
    pub fn move_screenshot(&mut self, old_path: &str, new_path: &str) -> Result<()> {
        self.conn.execute("UPDATE screenshots SET real_path = ?2, state = 'done' WHERE real_path = ?1", params![old_path, new_path])?;
        Ok(())
    }

    /// A listed picture whose file is gone; it comes back if the file turns up again.
    pub fn screenshot_missing(&mut self, path: &str) -> Result<()> {
        self.conn.execute("UPDATE screenshots SET state = 'missing' WHERE real_path = ?1 AND state != 'removed'", params![path])?;
        Ok(())
    }

    /// Takes a screenshot off the list (the file is left alone). It stays off even if
    /// the game log mentioning it is read again.
    pub fn remove_screenshot(&mut self, real_path: &str) -> Result<()> {
        self.conn.execute("UPDATE screenshots SET state = 'removed' WHERE real_path = ?1", params![real_path])?;
        Ok(())
    }

    /// Every note you've written, by user ID.
    pub fn all_notes(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT user_id, note FROM user_notes ORDER BY user_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// When VRC-LC first saw each friend on your list (the friendship's start, for
    /// friends added since you started using VRC-LC).
    pub fn friends_first_seen(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut stmt = self.conn.prepare(
            "SELECT f.user_id, COALESCE((SELECT MAX(l.time) FROM friend_log l WHERE l.user_id = f.user_id AND l.kind = 'added'), f.first_seen)
             FROM friends f WHERE f.removed_at IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Your private note about a user, if any.
    pub fn note(&self, user_id: &str) -> Result<Option<String>> {
        self.conn.query_row("SELECT note FROM user_notes WHERE user_id = ?1", [user_id], |r| r.get(0)).optional()
    }

    /// Saves a note; an empty note deletes it.
    pub fn set_note(&mut self, user_id: &str, note: &str, now: NaiveDateTime) -> Result<()> {
        let note = note.trim();
        if note.is_empty() {
            self.conn.execute("DELETE FROM user_notes WHERE user_id = ?1", [user_id])?;
        } else {
            self.conn.execute(
                "INSERT INTO user_notes(user_id, note, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(user_id) DO UPDATE SET note = excluded.note, updated_at = excluded.updated_at",
                params![user_id, note, fmt_time(now)],
            )?;
        }
        Ok(())
    }

    /// How long you've spent in the same instance as this user, in minutes.
    pub fn minutes_together(&self, user_id: &str) -> Result<i64> {
        // A visit ends when they left, or when you left the instance.
        let mut stmt = self.conn.prepare(
            "SELECT pv.joined_at, COALESCE(pv.left_at, i.left_at) FROM player_visits pv
             JOIN instances i ON i.id = pv.instance_id WHERE pv.user_id = ?1",
        )?;
        let rows = stmt.query_map([user_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
        let mut total = 0;
        for row in rows {
            let (from, to) = row?;
            if let (Some(a), Some(b)) = (parse_time(&from), to.as_deref().and_then(parse_time)) {
                total += (b - a).num_minutes().max(0);
            }
        }
        Ok(total)
    }

    /// When a friend tends to be online: minutes per weekday (Monday first) and hour,
    /// from the online/offline changes VRC-LC saw. Sessions without a seen end count
    /// for at most two hours.
    pub fn activity(&self, user_id: &str) -> Result<[[u32; 24]; 7]> {
        self.activity_since(user_id, NaiveDateTime::MIN)
    }

    /// Like [`History::activity`], counting only time after `since`.
    pub fn activity_since(&self, user_id: &str, since: NaiveDateTime) -> Result<[[u32; 24]; 7]> {
        use chrono::{Datelike, Duration, Timelike};
        let mut grid = [[0u32; 24]; 7];
        let mut stmt = self.conn.prepare("SELECT time, kind FROM friend_feed WHERE user_id = ?1 AND time >= ?2 ORDER BY time, id")?;
        let rows = stmt.query_map(params![user_id, fmt_time(since)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut add = |from: NaiveDateTime, to: NaiveDateTime| {
            let mut t = from;
            while t < to {
                let next = (t + Duration::minutes(1)).min(to);
                grid[t.weekday().num_days_from_monday() as usize][t.hour() as usize] += 1;
                t = next;
            }
        };
        let cap = Duration::hours(2);
        let mut online_since: Option<NaiveDateTime> = None;
        for row in rows {
            let (time, kind) = row?;
            let Some(t) = parse_time(&time) else { continue };
            match kind.as_str() {
                "online" | "moved" | "status" => {
                    if online_since.is_none() {
                        online_since = Some(t);
                    }
                }
                "offline" => {
                    if let Some(start) = online_since.take() {
                        add(start, t.min(start + cap * 6));
                    }
                }
                _ => {}
            }
        }
        if let Some(start) = online_since {
            add(start, start + cap);
        }
        Ok(grid)
    }

    /// Your own play sessions after `since` as (start, end), from the instances you visited.
    /// An instance without a recorded end counts until now if it's the newest, else 2 hours.
    fn my_sessions(&self, since: NaiveDateTime) -> Result<Vec<(NaiveDateTime, NaiveDateTime)>> {
        let mut stmt = self.conn.prepare("SELECT joined_at, left_at FROM instances WHERE joined_at >= ?1 ORDER BY joined_at")?;
        let rows: Vec<(String, Option<String>)> =
            stmt.query_map([fmt_time(since)], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?;
        let now = chrono::Local::now().naive_local();
        let n = rows.len();
        Ok(rows
            .into_iter()
            .enumerate()
            .filter_map(|(i, (a, b))| {
                let start = parse_time(&a)?;
                let end = match b.as_deref().and_then(parse_time) {
                    Some(e) => e,
                    None if i + 1 == n => now,
                    None => start + chrono::Duration::hours(2),
                };
                Some((start, end.max(start)))
            })
            .collect())
    }

    /// When you play: minutes per weekday (Monday first) and hour, after `since`.
    pub fn my_activity(&self, since: NaiveDateTime) -> Result<[[u32; 24]; 7]> {
        use chrono::{Datelike, Duration, Timelike};
        let mut grid = [[0u32; 24]; 7];
        for (from, to) in self.my_sessions(since)? {
            let mut t = from;
            while t < to {
                grid[t.weekday().num_days_from_monday() as usize][t.hour() as usize] += 1;
                t += Duration::minutes(1);
            }
        }
        Ok(grid)
    }

    /// Hours played per day for the last `days` days, oldest first.
    pub fn daily_playtime(&self, days: i64) -> Result<Vec<(chrono::NaiveDate, f32)>> {
        let today = chrono::Local::now().date_naive();
        let first = today - chrono::Duration::days(days - 1);
        let mut hours = vec![0f32; days.max(0) as usize];
        for (from, to) in self.my_sessions(first.and_hms_opt(0, 0, 0).unwrap_or(NaiveDateTime::MIN))? {
            let mut t = from;
            while t < to {
                let day_end = (t.date() + chrono::Duration::days(1)).and_hms_opt(0, 0, 0).unwrap_or(to);
                let end = day_end.min(to);
                let i = (t.date() - first).num_days();
                if (0..days).contains(&i) {
                    hours[i as usize] += (end - t).num_minutes() as f32 / 60.0;
                }
                t = end;
            }
        }
        Ok(hours.into_iter().enumerate().map(|(i, h)| (first + chrono::Duration::days(i as i64), h)).collect())
    }

    /// Worlds you visited most after `since`: (world ID, name, visits, minutes), most first.
    /// Names of worlds you've been in, by world ID (from the game log).
    pub fn world_names(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT world_id, MAX(world_name) FROM instances WHERE COALESCE(world_name, '') != '' GROUP BY world_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect()
    }

    pub fn most_visited_worlds(&self, since: NaiveDateTime, limit: usize) -> Result<Vec<(String, String, u32, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT world_id, MAX(COALESCE(world_name, '')), COUNT(*) FROM instances WHERE joined_at >= ?1
             GROUP BY world_id ORDER BY COUNT(*) DESC LIMIT ?2",
        )?;
        let rows: Vec<(String, String, u32)> =
            stmt.query_map(params![fmt_time(since), limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_>>()?;
        rows.into_iter().map(|(id, name, n)| Ok((id.clone(), name, n, self.world_stats(&id)?.2))).collect()
    }

    /// For a world: how many times you've been, when last, and minutes spent there.
    pub fn world_stats(&self, world_id: &str) -> Result<(u32, Option<NaiveDateTime>, i64)> {
        let mut stmt = self.conn.prepare("SELECT joined_at, left_at FROM instances WHERE world_id = ?1")?;
        let rows: Vec<(String, Option<String>)> = stmt.query_map([world_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?;
        let mut last = None;
        let mut minutes = 0;
        for (a, b) in &rows {
            let Some(start) = parse_time(a) else { continue };
            last = last.max(Some(start));
            if let Some(end) = b.as_deref().and_then(parse_time) {
                minutes += (end - start).num_minutes().max(0);
            }
        }
        Ok((rows.len() as u32, last, minutes))
    }

    /// For a group: how many of its instances you've joined, and when last.
    pub fn group_stats(&self, group_id: &str) -> Result<(u32, Option<NaiveDateTime>)> {
        let pattern = format!("%({group_id})%");
        let (n, last): (i64, Option<String>) =
            self.conn.query_row("SELECT COUNT(*), MAX(joined_at) FROM instances WHERE location LIKE ?1", [pattern], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((n as u32, last.as_deref().and_then(parse_time)))
    }

    /// When VRC-LC first saw this person on your friends list.
    pub fn friended_at(&self, user_id: &str) -> Result<Option<NaiveDateTime>> {
        let t: Option<String> = self.conn.query_row("SELECT first_seen FROM friends WHERE user_id = ?1", [user_id], |r| r.get(0)).optional()?;
        Ok(t.as_deref().and_then(parse_time))
    }

    /// The last online/offline change seen for a friend: (time, went online).
    pub fn last_presence_change(&self, user_id: &str) -> Result<Option<(NaiveDateTime, bool)>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT time, kind FROM friend_feed WHERE user_id = ?1 AND kind IN ('online', 'offline') ORDER BY time DESC, id DESC LIMIT 1",
                [user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(t, k)| Some((parse_time(&t)?, k == "online"))))
    }

    /// When you were last in the same instance as this user, and how often.
    pub fn times_met(&self, user_id: &str) -> Result<(usize, Option<NaiveDateTime>)> {
        let (count, last): (i64, Option<String>) = self.conn.query_row(
            "SELECT COUNT(DISTINCT instance_id), MAX(joined_at) FROM player_visits WHERE user_id = ?1",
            [user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((count as usize, last.as_deref().and_then(parse_time)))
    }
}

const INSTANCE_SELECT: &str =
    "SELECT id, location, world_name, joined_at, left_at FROM instances";

fn instance_from_row(r: &rusqlite::Row<'_>) -> Result<Option<InstanceVisit>> {
    let location: String = r.get(1)?;
    let joined: String = r.get(3)?;
    let left: Option<String> = r.get(4)?;
    let (Some(location), Some(joined_at)) = (Location::parse(&location), parse_time(&joined)) else {
        return Ok(None);
    };
    Ok(Some(InstanceVisit {
        id: r.get(0)?,
        location,
        world_name: r.get(2)?,
        joined_at,
        left_at: left.as_deref().and_then(parse_time),
    }))
}

fn open_instance(tx: &Transaction<'_>, log_file: &str) -> Result<Option<i64>> {
    tx.query_row(
        "SELECT id FROM instances WHERE log_file = ?1 AND left_at IS NULL ORDER BY id DESC LIMIT 1",
        [log_file],
        |r| r.get(0),
    )
    .optional()
}

fn close_instance(tx: &Transaction<'_>, id: i64, time: &str) -> Result<()> {
    tx.execute("UPDATE instances SET left_at = ?2 WHERE id = ?1 AND left_at IS NULL", params![id, time])?;
    tx.execute("UPDATE player_visits SET left_at = ?2 WHERE instance_id = ?1 AND left_at IS NULL", params![id, time])?;
    Ok(())
}

fn feed(tx: &Transaction<'_>, time: &str, kind: &str, instance: Option<i64>, user_id: Option<&str>, name: Option<&str>, detail: Option<&str>) -> Result<()> {
    tx.execute(
        "INSERT INTO feed(time, kind, instance_id, user_id, name, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![time, kind, instance, user_id, name, detail],
    )?;
    Ok(())
}

fn apply(tx: &Transaction<'_>, log_file: &str, ev: &TimedEvent) -> Result<()> {
    let time = fmt_time(ev.time);
    let open = open_instance(tx, log_file)?;
    match &ev.event {
        Event::JoiningInstance(loc) => {
            if let Some(id) = open {
                close_instance(tx, id, &time)?;
            }
            let pending: Option<String> = tx
                .query_row("SELECT pending_world_name FROM log_files WHERE path = ?1", [log_file], |r| r.get(0))
                .optional()?
                .flatten();
            tx.execute(
                "INSERT INTO instances(log_file, location, world_id, instance_name, access, owner_id, region, world_name, joined_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    log_file,
                    loc.raw,
                    loc.world_id,
                    loc.instance_name,
                    loc.access.to_string(),
                    loc.owner_id,
                    loc.region,
                    pending,
                    time
                ],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute("UPDATE log_files SET pending_world_name = NULL WHERE path = ?1", [log_file])?;
            feed(tx, &time, "join_instance", Some(id), None, None, None)?;
        }
        Event::EnteredWorld { name } => {
            let current: Option<(i64, Option<String>)> = match open {
                Some(id) => Some(tx.query_row("SELECT id, world_name FROM instances WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?),
                None => None,
            };
            match current {
                // The name arrived after the join line.
                Some((id, None)) => {
                    tx.execute("UPDATE instances SET world_name = ?2 WHERE id = ?1", params![id, name])?;
                    feed(tx, &time, "world", Some(id), None, None, Some(name))?;
                }
                // A repeat of the current world's name.
                Some((_, Some(existing))) if &existing == name => {}
                // The next world's name, before its join line.
                _ => {
                    tx.execute("UPDATE log_files SET pending_world_name = ?2 WHERE path = ?1", params![log_file, name])?;
                    feed(tx, &time, "world", None, None, None, Some(name))?;
                }
            }
        }
        Event::PlayerJoined { name, user_id } => {
            if let Some(id) = open {
                let already: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM player_visits WHERE instance_id = ?1 AND user_id = ?2 AND left_at IS NULL)",
                    params![id, user_id],
                    |r| r.get(0),
                )?;
                if !already {
                    tx.execute(
                        "INSERT INTO player_visits(instance_id, user_id, name, joined_at) VALUES (?1, ?2, ?3, ?4)",
                        params![id, user_id, name, time],
                    )?;
                    feed(tx, &time, "player_joined", Some(id), Some(user_id), Some(name), None)?;
                }
            }
        }
        Event::PlayerLeft { name, user_id } => {
            if let Some(id) = open {
                let changed = tx.execute(
                    "UPDATE player_visits SET left_at = ?3 WHERE instance_id = ?1 AND user_id = ?2 AND left_at IS NULL",
                    params![id, user_id, time],
                )?;
                if changed > 0 {
                    feed(tx, &time, "player_left", Some(id), Some(user_id), Some(name), None)?;
                }
            }
        }
        Event::AvatarChanged { player, avatar } => {
            feed(tx, &time, "avatar", open, None, Some(player), Some(avatar))?;
        }
        Event::Screenshot { windows_path } => {
            tx.execute(
                "INSERT INTO screenshots(windows_path, taken_at, instance_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT(windows_path) DO UPDATE SET instance_id = COALESCE(screenshots.instance_id, excluded.instance_id)",
                params![windows_path, time, open],
            )?;
            feed(tx, &time, "screenshot", open, None, None, Some(windows_path))?;
        }
        Event::VideoPlay { url } => {
            feed(tx, &time, "video", open, None, None, Some(url))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::parse_line;

    fn events(lines: &[&str]) -> Vec<TimedEvent> {
        lines.iter().filter_map(|l| parse_line(l)).collect()
    }

    const SESSION: &[&str] = &[
        "2026.11.03 09:29:28 Debug      -  [Behaviour] Entering Room: Test World",
        "2026.11.03 09:29:28 Debug      -  [Behaviour] Joining wrld_a:1~private(usr_me)~region(us)",
        "2026.11.03 09:29:28 Debug      -  [Behaviour] Joining or Creating Room: Test World",
        "2026.11.03 09:29:39 Debug      -  [Behaviour] OnPlayerJoined Me (usr_me)",
        "2026.11.03 09:30:00 Debug      -  [Behaviour] OnPlayerJoined Friend (usr_friend)",
        "2026.11.03 09:30:00 Debug      -  [Behaviour] OnPlayerJoined Friend (usr_friend)",
        "2026.11.03 09:31:00 Debug      -  [Behaviour] Switching Friend to avatar Fox",
        "2026.11.03 09:35:00 Debug      -  [Behaviour] OnPlayerLeft Friend (usr_friend)",
    ];

    #[test]
    fn records_a_session() {
        let mut h = History::open_in_memory().unwrap();
        h.record("log1", 100, &events(SESSION)).unwrap();

        let cur = h.current_instance("log1").unwrap().unwrap();
        // "Entering Room" came before "Joining", as in a real log.
        assert_eq!(cur.world_name.as_deref(), Some("Test World"));
        let present = h.players(cur.id, true).unwrap();
        assert_eq!(present.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Me"]);
        let all = h.players(cur.id, false).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all[1].left_at.is_some());

        let feed = h.recent_feed(10).unwrap();
        assert_eq!(feed.len(), 6, "{feed:#?}");
        assert!(matches!(feed[0].event, Event::PlayerLeft { .. }));
        assert_eq!(h.imported_offset("log1").unwrap(), 100);
    }

    #[test]
    fn import_resumes_across_calls_and_handles_name_after_join() {
        let mut h = History::open_in_memory().unwrap();
        h.record("log1", 10, &events(&SESSION[..2])).unwrap();
        h.record("log1", 20, &events(&SESSION[2..])).unwrap();
        let cur = h.current_instance("log1").unwrap().unwrap();
        assert_eq!(cur.world_name.as_deref(), Some("Test World"));

        h.record(
            "log1",
            30,
            &events(&[
                "2026.11.03 10:00:00 Debug      -  [Behaviour] Joining wrld_b:2~hidden(usr_x)",
                "2026.11.03 10:00:01 Debug      -  [Behaviour] Joining or Creating Room: Second",
            ]),
        )
        .unwrap();
        let visits = h.recent_instances(10).unwrap();
        assert_eq!(visits.len(), 2);
        assert_eq!(visits[0].world_name.as_deref(), Some("Second"));
        assert_eq!(visits[1].left_at.map(fmt_time).as_deref(), Some("2026-11-03 10:00:00"));
        // Everyone still in the old instance left with the player.
        assert!(h.players(visits[1].id, true).unwrap().is_empty());
    }

    #[test]
    fn someone_else_leaving_keeps_you_in_the_instance() {
        let mut h = History::open_in_memory().unwrap();
        let mut lines = SESSION.to_vec();
        // VRChat logs this pair whenever any player leaves.
        lines.push("2026.11.03 09:40:00 Debug      -  [Behaviour] OnPlayerLeftRoom");
        h.record("log1", 100, &events(&lines)).unwrap();
        let cur = h.current_instance("log1").unwrap().expect("still in the instance");
        assert_eq!(h.players(cur.id, true).unwrap().len(), 1);
    }

    #[test]
    fn ending_a_log_closes_the_open_instance() {
        let mut h = History::open_in_memory().unwrap();
        h.record("log1", 100, &events(SESSION)).unwrap();
        h.end_log("log1").unwrap();
        assert!(h.current_instance("log1").unwrap().is_none());
        assert!(h.is_ended("log1").unwrap());
        let visit = &h.recent_instances(1).unwrap()[0];
        assert_eq!(visit.left_at.map(fmt_time).as_deref(), Some("2026-11-03 09:35:00"));
    }

    #[test]
    fn world_and_group_stats() {
        let mut h = History::open_in_memory().unwrap();
        let mut lines = SESSION.to_vec();
        lines.push("2026.11.03 10:00:00 Debug      -  [Behaviour] Entering Room: Club");
        lines.push("2026.11.03 10:00:00 Debug      -  [Behaviour] Joining wrld_b:9~group(grp_x)~groupAccessType(public)~region(us)");
        h.record("log1", 100, &events(&lines)).unwrap();
        h.end_log("log1").unwrap();
        let (visits, last, minutes) = h.world_stats("wrld_a").unwrap();
        assert_eq!(visits, 1);
        assert_eq!(last.unwrap().format("%H:%M").to_string(), "09:29");
        assert!(minutes >= 30, "left when the next instance started");
        assert_eq!(h.group_stats("grp_x").unwrap().0, 1);
        let top = h.most_visited_worlds(NaiveDateTime::MIN, 5).unwrap();
        assert_eq!(top.len(), 2);
        let grid = h.my_activity(NaiveDateTime::MIN).unwrap();
        assert!(grid[1][9] > 0, "Tuesday 09:00");
    }

    #[test]
    fn screenshots_get_the_players_present() {
        let mut h = History::open_in_memory().unwrap();
        let mut lines = SESSION.to_vec();
        lines.insert(5, r"2026.11.03 09:32:00 Debug      -  [VRC Camera] Took screenshot to: C:\shots\a.png");
        h.record("log1", 100, &events(&lines)).unwrap();
        let pending = h.pending_screenshots().unwrap();
        assert_eq!(pending.len(), 1);
        let p = &pending[0];
        assert_eq!(p.info.world_name, "Test World");
        assert_eq!(p.info.instance, "wrld_a:1~private(usr_me)~region(us)");
        let names: Vec<_> = p.info.players.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["Me", "Friend"], "Friend left at 09:35, after the picture");

        h.screenshot_result(p, Some(Path::new("/real/a.png")), "done").unwrap();
        assert!(h.pending_screenshots().unwrap().is_empty());
        let found = h.screenshots("friend", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "/real/a.png");
        assert!(h.screenshots("nobody", 10).unwrap().is_empty());
        assert_eq!(h.screenshots("", 10).unwrap().len(), 1);
    }

    #[test]
    fn time_together_and_activity() {
        use crate::friends::FriendChange;
        let mut h = History::open_in_memory().unwrap();
        h.record("log1", 100, &events(SESSION)).unwrap();
        // Friend: joined 09:30, left 09:35.
        assert_eq!(h.minutes_together("usr_friend").unwrap(), 5);

        let t = |s: &str| parse_time(s).unwrap();
        // Wednesday 2026-11-04, online 21:30 to 22:15.
        h.record_friend_change(t("2026-11-04 21:30:00"), &FriendChange::CameOnline { user_id: "usr_a".into(), name: "A".into(), location: String::new() }).unwrap();
        h.record_friend_change(t("2026-11-04 22:15:00"), &FriendChange::WentOffline { user_id: "usr_a".into(), name: "A".into() }).unwrap();
        let grid = h.activity("usr_a").unwrap();
        assert_eq!(grid[2][21], 30);
        assert_eq!(grid[2][22], 15);
        assert_eq!(grid.iter().flatten().sum::<u32>(), 45);
    }

    #[test]
    fn notes_and_meetings() {
        let mut h = History::open_in_memory().unwrap();
        let now = parse_time("2026-11-05 10:00:00").unwrap();
        assert_eq!(h.note("usr_friend").unwrap(), None);
        h.set_note("usr_friend", "  met at the cabin  ", now).unwrap();
        assert_eq!(h.note("usr_friend").unwrap().as_deref(), Some("met at the cabin"));
        h.set_note("usr_friend", "", now).unwrap();
        assert_eq!(h.note("usr_friend").unwrap(), None);

        h.record("log1", 100, &events(SESSION)).unwrap();
        let (count, last) = h.times_met("usr_friend").unwrap();
        assert_eq!(count, 1);
        assert_eq!(last.map(fmt_time).as_deref(), Some("2026-11-03 09:30:00"));
    }

    #[test]
    fn v4_migration_reimports_logs_still_on_disk() {
        let dir = std::env::temp_dir().join(format!("vrclc-history-v4-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("history.sqlite3");
        let kept = dir.join("output_log_kept.txt");
        std::fs::write(&kept, "").unwrap();
        let kept_key = kept.to_string_lossy().into_owned();
        {
            let mut h = History::open(&db).unwrap();
            h.record(&kept_key, 100, &events(SESSION)).unwrap();
            h.record("/gone/output_log_old.txt", 50, &events(SESSION)).unwrap();
            h.conn.pragma_update(None, "user_version", 3).unwrap();
            h.conn.execute("DROP TABLE screenshots", []).unwrap();
        }
        let h = History::open(&db).unwrap();
        assert_eq!(h.imported_offset(&kept_key).unwrap(), 0, "to be read again");
        assert_eq!(h.imported_offset("/gone/output_log_old.txt").unwrap(), 50, "kept as is");
        assert_eq!(h.recent_instances(10).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn survives_reopening_the_file() {
        let path = std::env::temp_dir().join(format!("vrclc-history-test-{}.sqlite3", std::process::id()));
        {
            let mut h = History::open(&path).unwrap();
            h.record("log1", 100, &events(SESSION)).unwrap();
        }
        let h = History::open(&path).unwrap();
        assert_eq!(h.imported_offset("log1").unwrap(), 100);
        assert_eq!(h.recent_instances(10).unwrap().len(), 1);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
