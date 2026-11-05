//! Runs the automation: your apps start with VRChat (and stop with it), and VRChat is
//! started again after a crash if you asked for that.

use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::SystemTime;

use vrclc_core::automation::{Action, Automation, AutomationSettings, crash_dir, crashed_since};
use vrclc_core::process::vrchat_running;
use vrclc_core::VrchatInstall;

use crate::MainWindow;

struct Started {
    child: Child,
    stop_with_vrchat: bool,
}

#[derive(Default)]
struct State {
    automation: Automation,
    started: Vec<Started>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Call every few seconds. `last_location` is the instance you were last in.
pub fn tick(ui: &MainWindow, settings: &AutomationSettings, install: Option<&VrchatInstall>, last_location: impl Fn() -> Option<String>) {
    let running = vrchat_running();
    let crash_folder = install.map(crash_dir);
    let actions = STATE.with(|s| {
        s.borrow_mut().automation.tick(running, SystemTime::now(), settings, |since| crash_folder.as_deref().is_some_and(|d| crashed_since(d, since)))
    });
    for action in actions {
        match action {
            Action::StartApps => start_apps(settings),
            Action::StopApps => stop_apps(),
            Action::RestartVrchat { rejoin } => {
                let location = if rejoin { last_location() } else { None };
                vrclc_core::applog::info(&format!("VRChat crashed; starting it again{}", if location.is_some() { " in the same instance" } else { "" }));
                match vrclc_core::launch::launch_vrchat(location.as_deref()) {
                    Ok(()) => crate::account_ui::toast(ui, "VRChat crashed. Starting it again…"),
                    Err(e) => crate::account_ui::toast(ui, &format!("VRChat crashed, and couldn't be started again: {e}")),
                }
            }
            Action::TooManyCrashes => {
                vrclc_core::applog::warn("VRChat crashed again; not restarting it after repeated crashes");
                crate::account_ui::toast(ui, "VRChat crashed again. Not restarting it, since it keeps crashing.");
            }
        }
    }
}

fn start_apps(settings: &AutomationSettings) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        for app in settings.launch_apps.iter().filter(|a| !a.command.trim().is_empty()) {
            // Its own process group, so stopping it also stops anything it started.
            let spawned = Command::new("sh")
                .arg("-c")
                .arg(&app.command)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn();
            match spawned {
                Ok(child) => {
                    vrclc_core::applog::info(&format!("started with VRChat: {}", app.command));
                    s.started.push(Started { child, stop_with_vrchat: app.stop_with_vrchat });
                }
                Err(e) => vrclc_core::applog::warn(&format!("couldn't start {}: {e}", app.command)),
            }
        }
    });
}

fn stop_apps() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut keep = Vec::new();
        for mut started in s.started.drain(..) {
            if !started.stop_with_vrchat {
                keep.push(started);
                continue;
            }
            if matches!(started.child.try_wait(), Ok(None)) {
                // Ask the whole group to close, the way a desktop session would.
                let _ = Command::new("kill").arg("-TERM").arg(format!("-{}", started.child.id())).status();
            }
            let _ = started.child.try_wait();
        }
        s.started = keep;
    });
}
