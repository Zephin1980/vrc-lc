//! Discord Rich Presence: shows the world you're in on your Discord profile.
//!
//! Discord's local IPC socket is found in `$XDG_RUNTIME_DIR` and the Flatpak and Snap
//! locations. It needs an application ID from Discord's developer portal; the
//! application's name is what Discord shows after "Playing".

use std::sync::mpsc;
use std::time::Duration;

use chrono::{Local, NaiveDateTime, TimeZone};
use discord_rich_presence::activity::{Activity, Assets, Button, Party, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde::{Deserialize, Serialize};

use crate::location::{Access, Location};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    pub enabled: bool,
    /// The Discord application ID ("client ID").
    pub application_id: String,
    /// Show the world name even in Invite and Invite+ instances.
    pub show_private_worlds: bool,
    /// Offer a "Join" button for public instances.
    pub join_button: bool,
}

impl Default for DiscordSettings {
    fn default() -> Self {
        Self { enabled: false, application_id: String::new(), show_private_worlds: false, join_button: true }
    }
}

/// What the game log says about where you are.
#[derive(Debug, Clone, PartialEq)]
pub struct PresenceInput {
    pub location: Location,
    pub world_name: Option<String>,
    pub players: usize,
    pub since: NaiveDateTime,
}

/// Extra world details from the API, when known.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldDetails {
    pub capacity: u32,
    pub thumbnail_url: String,
}

/// The presence to show, in plain values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceSpec {
    pub details: String,
    pub state: String,
    pub image_url: Option<String>,
    pub image_text: String,
    pub start_unix: i64,
    pub party: Option<(i32, i32)>,
    pub join_url: Option<String>,
}

/// Builds the presence for where you are. `None` means "show nothing".
pub fn presence_for(input: Option<&PresenceInput>, world: Option<&WorldDetails>, settings: &DiscordSettings) -> Option<PresenceSpec> {
    if !settings.enabled {
        return None;
    }
    let input = input?;
    let start_unix = Local.from_local_datetime(&input.since).earliest().map(|t| t.timestamp()).unwrap_or(0);
    let private = matches!(input.location.access, Access::Invite | Access::InvitePlus);
    if private && !settings.show_private_worlds {
        return Some(PresenceSpec {
            details: "In a private world".into(),
            state: String::new(),
            image_url: None,
            image_text: String::new(),
            start_unix,
            party: None,
            join_url: None,
        });
    }
    let name = input.world_name.clone().unwrap_or_else(|| "A VRChat world".into());
    let region = input.location.region.as_deref().map(|r| format!(", {}", r.to_uppercase())).unwrap_or_default();
    let capacity = world.map(|w| w.capacity).filter(|c| *c > 0);
    let state = match capacity {
        Some(cap) => format!("{} instance{region} ({} of {cap})", input.location.access, input.players),
        None => format!("{} instance{region} ({} here)", input.location.access, input.players),
    };
    let join_url = (settings.join_button && input.location.access == Access::Public).then(|| {
        let instance = input.location.raw.split_once(':').map(|(_, i)| i).unwrap_or("");
        format!("https://vrchat.com/home/launch?worldId={}&instanceId={instance}", input.location.world_id)
    });
    Some(PresenceSpec {
        details: name.clone(),
        state,
        image_url: world.map(|w| w.thumbnail_url.clone()).filter(|u| u.starts_with("https://")),
        image_text: name,
        start_unix,
        party: capacity.map(|cap| (input.players as i32, cap as i32)),
        join_url,
    })
}

enum Message {
    Show { application_id: String, spec: Option<PresenceSpec> },
    Stop,
}

/// Whether Rich Presence is reaching Discord, for the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// Nothing sent yet (or no application ID).
    Idle,
    Connected,
    /// Discord isn't running (or refused the connection).
    NotRunning,
}

static CONNECTION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn connection() -> Connection {
    match CONNECTION.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Connection::Connected,
        2 => Connection::NotRunning,
        _ => Connection::Idle,
    }
}

fn set_connection(c: Connection) {
    let v = match c {
        Connection::Idle => 0,
        Connection::Connected => 1,
        Connection::NotRunning => 2,
    };
    CONNECTION.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// Talks to Discord on its own thread, since the IPC calls block. Reconnects on the next
/// update after Discord restarts; repeats of the same presence aren't resent.
pub struct DiscordPresence {
    tx: mpsc::Sender<Message>,
}

impl Default for DiscordPresence {
    fn default() -> Self {
        Self::start()
    }
}

impl DiscordPresence {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("vrclc-discord".into()).spawn(move || run(rx)).expect("discord thread");
        Self { tx }
    }

    /// Shows `spec`, or clears the presence with `None`.
    pub fn show(&self, application_id: &str, spec: Option<PresenceSpec>) {
        let _ = self.tx.send(Message::Show { application_id: application_id.to_string(), spec });
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Stop);
    }
}

fn run(rx: mpsc::Receiver<Message>) {
    let mut client: Option<(String, DiscordIpcClient)> = None;
    let mut last: Option<PresenceSpec> = None;
    while let Ok(msg) = rx.recv() {
        let Message::Show { application_id, spec } = msg else { break };
        if application_id.is_empty() {
            continue;
        }
        if spec == last && client.as_ref().is_some_and(|(id, _)| *id == application_id) {
            continue;
        }
        // Connect, or reconnect for a new application ID.
        if client.as_ref().is_none_or(|(id, _)| *id != application_id) {
            if let Some((_, mut old)) = client.take() {
                let _ = old.close();
            }
            let mut c = DiscordIpcClient::new(&application_id);
            if c.connect().is_err() {
                // Discord isn't running; try again with the next update.
                set_connection(Connection::NotRunning);
                continue;
            }
            set_connection(Connection::Connected);
            client = Some((application_id.clone(), c));
        }
        let (_, c) = client.as_mut().expect("connected above");
        let result = match &spec {
            Some(s) => c.set_activity(activity(s)),
            None => c.clear_activity(),
        };
        if result.is_err() {
            // The socket went away (Discord restarted); reconnect next time.
            set_connection(Connection::NotRunning);
            client = None;
            last = None;
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        last = spec;
    }
    if let Some((_, mut c)) = client {
        let _ = c.clear_activity();
        let _ = c.close();
    }
}

fn activity(s: &PresenceSpec) -> Activity<'_> {
    let mut a = Activity::new().details(s.details.as_str()).timestamps(Timestamps::new().start(s.start_unix));
    if !s.state.is_empty() {
        a = a.state(s.state.as_str());
    }
    if let Some(url) = &s.image_url {
        a = a.assets(Assets::new().large_image(url.as_str()).large_text(s.image_text.as_str()));
    }
    if let Some((size, max)) = s.party {
        a = a.party(Party::new().size([size, max]));
    }
    if let Some(url) = &s.join_url {
        a = a.buttons(vec![Button::new("Join", url.as_str())]);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(loc: &str) -> PresenceInput {
        PresenceInput {
            location: Location::parse(loc).unwrap(),
            world_name: Some("Cozy Cabin".into()),
            players: 7,
            since: NaiveDateTime::parse_from_str("2026-11-04 21:00:00", "%Y-%m-%d %H:%M:%S").unwrap(),
        }
    }

    fn on() -> DiscordSettings {
        DiscordSettings { enabled: true, application_id: "123".into(), ..DiscordSettings::default() }
    }

    #[test]
    fn public_instance_with_world_details() {
        let world = WorldDetails { capacity: 32, thumbnail_url: "https://example.invalid/thumb.png".into() };
        let p = presence_for(Some(&input("wrld_c:4242~region(eu)")), Some(&world), &on()).unwrap();
        assert_eq!(p.details, "Cozy Cabin");
        assert_eq!(p.state, "Public instance, EU (7 of 32)");
        assert_eq!(p.party, Some((7, 32)));
        assert_eq!(p.join_url.as_deref(), Some("https://vrchat.com/home/launch?worldId=wrld_c&instanceId=4242~region(eu)"));
        assert_eq!(p.image_url.as_deref(), Some("https://example.invalid/thumb.png"));
    }

    #[test]
    fn private_and_friends_instances() {
        let private = presence_for(Some(&input("wrld_c:1~private(usr_me)~region(us)")), None, &on()).unwrap();
        assert_eq!(private.details, "In a private world");
        assert_eq!(private.join_url, None);

        let shown = DiscordSettings { show_private_worlds: true, ..on() };
        assert_eq!(presence_for(Some(&input("wrld_c:1~private(usr_me)")), None, &shown).unwrap().details, "Cozy Cabin");

        let friends = presence_for(Some(&input("wrld_c:1~friends(usr_me)")), None, &on()).unwrap();
        assert_eq!(friends.state, "Friends instance (7 here)");
        assert_eq!(friends.join_url, None, "only public instances get a Join button");
    }

    #[test]
    fn nothing_when_off_or_not_in_a_world() {
        assert_eq!(presence_for(Some(&input("wrld_c:1")), None, &DiscordSettings::default()), None);
        assert_eq!(presence_for(None, None, &on()), None);
    }
}
