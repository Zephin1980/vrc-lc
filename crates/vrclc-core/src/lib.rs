//! VRC-LC core: everything that isn't UI.
//!
//! Finds VRChat's Proton prefix, reads its logs and turns them into a picture of where
//! the player is and who is with them. Frontends (the desktop app, the VR overlay, a
//! CLI) build on this crate.

pub mod brand;
pub mod account;
pub mod api;
pub mod automation;
pub mod applog;
pub mod discord;
pub mod export;
pub mod friend_history;
pub mod friends;
pub mod friends_list;
pub mod history;
pub mod images;
pub mod launch;
pub mod local_data;
pub mod location;
pub mod log;
pub mod notify;
pub mod overlay_protocol;
pub mod pipeline;
pub mod playerprefs;
pub mod process;
pub mod recorder;
pub mod screenshots;
pub mod secrets;
pub mod settings;
pub mod steam;
pub mod tail;

pub use location::{Access, Location};
pub use log::{Event, TimedEvent, parse_line};
pub use history::{FeedEvent, History, InstanceVisit, PlayerVisit};
pub use recorder::{RecordError, Recorder};
pub use settings::{Settings, Theme};
pub use steam::{VrchatInstall, find_vrchat};
pub use tail::LogTail;
