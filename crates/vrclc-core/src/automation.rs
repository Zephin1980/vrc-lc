//! Things VRC-LC can do when VRChat starts or stops: start your other apps, and start
//! VRChat again (back in the same instance) after a crash.
//!
//! A crash is recognised by the crash report VRChat writes into the prefix's
//! `AppData/Local/Temp/VRChat/VRChat/Crashes/` folder; a normal quit leaves none.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::steam::VrchatInstall;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchApp {
    /// A shell command, e.g. `obs --minimize-to-tray`.
    pub command: String,
    /// Close it again when VRChat exits.
    pub stop_with_vrchat: bool,
}

impl Default for LaunchApp {
    fn default() -> Self {
        Self { command: String::new(), stop_with_vrchat: true }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationSettings {
    pub launch_apps: Vec<LaunchApp>,
    /// Start VRChat again when it crashes.
    pub restart_after_crash: bool,
    /// …and go back to the instance you were in.
    pub rejoin_after_crash: bool,
}

/// What to do after a change in whether VRChat runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    StartApps,
    StopApps,
    /// Start VRChat again; `rejoin` asks to go back to the last instance.
    RestartVrchat { rejoin: bool },
    /// It crashed, but it was restarted too often recently; leave it.
    TooManyCrashes,
}

/// At most this many automatic restarts…
const MAX_RESTARTS: usize = 2;
/// …within this long, so a game that crashes on start doesn't loop forever.
const RESTART_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Follows VRChat starting and stopping.
#[derive(Debug, Default)]
pub struct Automation {
    /// False until the first tick, which only notes the current state: if VRChat was
    /// already running when VRC-LC opened, your apps were started (or not) back then.
    seen: bool,
    running: bool,
    started_at: Option<SystemTime>,
    restarts: Vec<SystemTime>,
}

impl Automation {
    /// Call regularly with whether VRChat runs, and whether a crash report appeared
    /// since it started (`crashed` is only looked at when it stops).
    pub fn tick(&mut self, running: bool, now: SystemTime, settings: &AutomationSettings, crashed: impl FnOnce(SystemTime) -> bool) -> Vec<Action> {
        let mut actions = Vec::new();
        if !self.seen {
            self.seen = true;
            self.running = running;
            self.started_at = running.then_some(now);
            return actions;
        }
        if running && !self.running {
            self.started_at = Some(now);
            if !settings.launch_apps.is_empty() {
                actions.push(Action::StartApps);
            }
        } else if !running && self.running {
            if settings.launch_apps.iter().any(|a| a.stop_with_vrchat) {
                actions.push(Action::StopApps);
            }
            let since = self.started_at.take().unwrap_or(now);
            if settings.restart_after_crash && crashed(since) {
                self.restarts.retain(|t| now.duration_since(*t).unwrap_or_default() < RESTART_WINDOW);
                if self.restarts.len() < MAX_RESTARTS {
                    self.restarts.push(now);
                    actions.push(Action::RestartVrchat { rejoin: settings.rejoin_after_crash });
                } else {
                    actions.push(Action::TooManyCrashes);
                }
            }
        }
        self.running = running;
        actions
    }
}

pub fn crash_dir(install: &VrchatInstall) -> PathBuf {
    install.prefix.join("drive_c/users/steamuser/AppData/Local/Temp/VRChat/VRChat/Crashes")
}

/// True if a crash report folder was created at or after `since`.
pub fn crashed_since(dir: &Path, since: SystemTime) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.filter_map(|e| e.ok()).any(|e| {
        e.file_name().to_string_lossy().starts_with("Crash_")
            && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t + Duration::from_secs(5) >= since)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    fn with_app(restart: bool) -> AutomationSettings {
        AutomationSettings {
            launch_apps: vec![LaunchApp { command: "true".into(), stop_with_vrchat: true }],
            restart_after_crash: restart,
            rejoin_after_crash: true,
        }
    }

    #[test]
    fn starts_and_stops_apps_with_vrchat() {
        let mut a = Automation::default();
        let s = with_app(false);
        assert_eq!(a.tick(false, at(0), &s, |_| false), []);
        assert_eq!(a.tick(true, at(1), &s, |_| false), [Action::StartApps]);
        assert_eq!(a.tick(true, at(2), &s, |_| false), [], "still running");
        assert_eq!(a.tick(false, at(3), &s, |_| true), [Action::StopApps], "restart is off");
    }

    #[test]
    fn vrchat_already_running_when_vrclc_opens() {
        let mut a = Automation::default();
        let s = with_app(true);
        assert_eq!(a.tick(true, at(0), &s, |_| false), [], "don't start apps a second time");
        assert_eq!(a.tick(false, at(9), &s, |since| since == at(0)), [Action::StopApps, Action::RestartVrchat { rejoin: true }]);
    }

    #[test]
    fn restarts_after_a_crash_but_not_forever() {
        let mut a = Automation::default();
        let s = with_app(true);
        let mut crashes = Vec::new();
        for i in 0..3 {
            a.tick(true, at(i * 60), &s, |_| false);
            crashes.push(a.tick(false, at(i * 60 + 30), &s, |since| since == at(i * 60)));
        }
        assert_eq!(crashes[0], [Action::StopApps, Action::RestartVrchat { rejoin: true }]);
        assert_eq!(crashes[1], [Action::StopApps, Action::RestartVrchat { rejoin: true }]);
        assert_eq!(crashes[2], [Action::StopApps, Action::TooManyCrashes]);

        // A normal quit (no crash report) doesn't restart.
        let mut b = Automation::default();
        b.tick(true, at(0), &s, |_| false);
        assert_eq!(b.tick(false, at(10), &s, |_| false), [Action::StopApps]);
    }

    #[test]
    fn finds_new_crash_reports() {
        let dir = std::env::temp_dir().join(format!("vrclc-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!crashed_since(&dir, SystemTime::now()), "no folder at all");
        std::fs::create_dir_all(dir.join("Crash_2026-11-03_173208578")).unwrap();
        let before = SystemTime::now() - Duration::from_secs(60);
        assert!(crashed_since(&dir, before));
        assert!(!crashed_since(&dir, SystemTime::now() + Duration::from_secs(60)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
