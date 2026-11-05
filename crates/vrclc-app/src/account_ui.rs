//! Connects the Account, Friends and Feed tabs to the core's account task, which runs on
//! its own thread with a Tokio runtime so network waits never freeze the window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use chrono::{Local, NaiveDateTime};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use tokio::sync::mpsc;
use vrclc_core::account::{self, AccountConfig, Command, FriendView, Update};
use vrclc_core::api::TwoFactorMethod;
use vrclc_core::friend_history::{FriendLogEntry, FriendLogKind};
use vrclc_core::friends::{FriendChange, Presence};
use vrclc_core::notify::notices_for;
use vrclc_core::{History, Settings};
use vrclc_core::secrets::SecretStore;

use crate::{EventRow, FriendRow, MainWindow};

/// How many feed and log rows to keep on screen.
const MAX_FEED: usize = 500;

/// UI-thread state the callbacks share.
#[derive(Default)]
struct UiState {
    two_factor_methods: Vec<TwoFactorMethod>,
    /// Newest first.
    feed: Vec<EventRow>,
    /// Newest first.
    friend_log: Vec<EventRow>,
}

pub fn start(ui: &MainWindow, settings: Arc<Mutex<Settings>>, tray_running: Arc<std::sync::atomic::AtomicBool>) {
    let (tx, rx) = mpsc::channel::<Command>(32);
    let state = Rc::new(RefCell::new(UiState::default()));
    load_saved(ui, &state);

    let weak = ui.as_weak();
    let tray_window = ui.as_weak();
    let run_in_tray = settings.lock().unwrap().run_in_tray;
    std::thread::Builder::new()
        .name("vrclc-account".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("Tokio runtime");
            rt.block_on(async move {
                if run_in_tray {
                    use ksni::TrayMethods;
                    let tray = crate::tray::AppTray { window: tray_window };
                    match tray.spawn().await {
                        Ok(handle) => {
                            tray_running.store(true, std::sync::atomic::Ordering::SeqCst);
                            // Keep the tray alive for the life of the app.
                            std::mem::forget(handle);
                        }
                        Err(e) => eprintln!("No tray available ({e}); VRC-LC will quit when its window closes."),
                    }
                }
                let store = SecretStore::detect().await;
                account::run(AccountConfig::default(), store, rx, move |update| {
                    let rules = settings.lock().unwrap().notifications.clone();
                    for notice in notices_for(&update, &rules) {
                        // Sending talks to D-Bus and can block briefly; keep it off the runtime.
                        tokio::task::spawn_blocking(move || {
                            let _ = notify_rust::Notification::new()
                                .appname("VRC-LC")
                                .summary(&notice.title)
                                .body(&notice.body)
                                .show();
                        });
                    }
                    let _ = weak.upgrade_in_event_loop(move |ui| UPDATE_STATE.with(|s| apply(&ui, &s.borrow(), update)));
                })
                .await;
            });
        })
        .expect("account thread");

    UPDATE_STATE.with(|s| *s.borrow_mut() = Some(state));

    ui.on_sign_in({
        let tx = tx.clone();
        move |user, pass| {
            let _ = tx.try_send(Command::SignIn { username: user.to_string(), password: pass.to_string() });
        }
    });
    ui.on_verify({
        let tx = tx.clone();
        move |index, code| {
            let method = UPDATE_STATE.with(|s| {
                s.borrow().as_ref().and_then(|st| st.borrow().two_factor_methods.get(index.max(0) as usize).copied())
            });
            if let Some(method) = method {
                let _ = tx.try_send(Command::Verify { method, code: code.to_string() });
            }
        }
    });
    ui.on_sign_out({
        let tx = tx.clone();
        move || {
            let _ = tx.try_send(Command::SignOut);
        }
    });
    ui.on_refresh_friends(move || {
        let _ = tx.try_send(Command::RefreshFriends);
    });
}

thread_local! {
    // The UI thread's copy of the shared state; updates arrive on the UI thread.
    static UPDATE_STATE: RefCell<Option<Rc<RefCell<UiState>>>> = const { RefCell::new(None) };
}

fn method_label(m: TwoFactorMethod) -> &'static str {
    match m {
        TwoFactorMethod::Totp => "Authenticator app",
        TwoFactorMethod::EmailOtp => "Code sent by email",
        TwoFactorMethod::RecoveryCode => "Recovery code",
    }
}

fn apply(ui: &MainWindow, state: &Option<Rc<RefCell<UiState>>>, update: Update) {
    let Some(state) = state else { return };
    match update {
        Update::Busy(text) => {
            ui.set_account_busy_text(text.into());
            if ui.get_account_state() != 2 {
                ui.set_account_state(3);
            }
        }
        Update::SignedOut { message } => {
            ui.set_account_state(0);
            ui.set_account_message(message.unwrap_or_default().into());
            ui.set_friends_summary("Sign in on the Account tab to see your friends.".into());
        }
        Update::NeedsTwoFactor { mut methods, message } => {
            // Offer the usual methods first; recovery codes last.
            methods.sort_by_key(|m| matches!(m, TwoFactorMethod::RecoveryCode));
            let labels: Vec<SharedString> = methods.iter().map(|m| method_label(*m).into()).collect();
            state.borrow_mut().two_factor_methods = methods;
            ui.set_two_factor_options(ModelRc::new(VecModel::from(labels)));
            ui.set_account_state(1);
            ui.set_account_message(message.unwrap_or_default().into());
        }
        Update::SignedIn { user, storage } => {
            ui.set_account_state(2);
            ui.set_account_message(SharedString::new());
            ui.set_signed_in_name(user.display_name.into());
            ui.set_sign_in_storage(storage.into());
        }
        Update::Friends(list) => show_friends(ui, &list),
        Update::FriendChange { time, change } => {
            push_feed(ui, state, time, describe_change(&change));
        }
        Update::Notification(n) => {
            let world = n.details.get("worldName").and_then(|v| v.as_str()).unwrap_or("");
            let text = match n.kind.as_str() {
                "invite" if !world.is_empty() => format!("{} invited you to {world}", n.sender_username),
                "invite" => format!("{} invited you", n.sender_username),
                "requestInvite" => format!("{} asked for an invite", n.sender_username),
                "friendRequest" => format!("{} sent a friend request", n.sender_username),
                other => format!("{} sent a notification ({other})", n.sender_username),
            };
            push_feed(ui, state, Local::now().naive_local(), text);
        }
        Update::FriendLog(entries) => {
            let mut st = state.borrow_mut();
            for e in entries {
                st.friend_log.insert(0, log_row(&e));
            }
            st.friend_log.truncate(MAX_FEED);
            ui.set_friend_log(ModelRc::new(VecModel::from(st.friend_log.clone())));
        }
        Update::Problem(text) => ui.set_account_message(text.into()),
    }
}

/// Shows the activity feed and friendship log saved by earlier runs.
fn load_saved(ui: &MainWindow, state: &Rc<RefCell<UiState>>) {
    let Some(history) = History::default_path().and_then(|p| History::open(&p).ok()) else { return };
    let mut st = state.borrow_mut();
    st.feed = history
        .recent_friend_feed(MAX_FEED)
        .unwrap_or_default()
        .iter()
        .map(|(time, change)| EventRow { time: day_time(*time).into(), text: describe_change(change).into() })
        .collect();
    st.friend_log = history.friend_log(MAX_FEED).unwrap_or_default().iter().map(log_row).collect();
    ui.set_feed(ModelRc::new(VecModel::from(st.feed.clone())));
    ui.set_friend_log(ModelRc::new(VecModel::from(st.friend_log.clone())));
}

/// "21:05" for today, "Nov 3 21:05" for earlier days.
fn day_time(t: NaiveDateTime) -> String {
    if t.date() == Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%b %-d %H:%M").to_string()
    }
}

fn log_row(e: &FriendLogEntry) -> EventRow {
    let text = match &e.kind {
        FriendLogKind::Added => format!("{} became your friend", e.display_name),
        FriendLogKind::Removed => format!("{} is no longer your friend", e.display_name),
        FriendLogKind::Renamed { from, to } => format!("{from} is now called {to}"),
        FriendLogKind::TrustChanged { from, to } => format!("{}: {from} → {to}", e.display_name),
    };
    // The log spans months, so always show the date.
    EventRow { time: e.time.format("%b %-d").to_string().into(), text: text.into() }
}

fn push_feed(ui: &MainWindow, state: &Rc<RefCell<UiState>>, time: NaiveDateTime, text: String) {
    let mut st = state.borrow_mut();
    st.feed.insert(0, EventRow { time: day_time(time).into(), text: text.into() });
    st.feed.truncate(MAX_FEED);
    ui.set_feed(ModelRc::new(VecModel::from(st.feed.clone())));
}

fn describe_change(change: &FriendChange) -> String {
    match change {
        FriendChange::CameOnline { name, location, .. } => format!("{name} came online ({})", place_word(location)),
        FriendChange::WentOffline { name, .. } => format!("{name} went offline"),
        FriendChange::Moved { name, location, .. } => format!("{name} is now {}", place_word(location)),
        FriendChange::StatusChanged { name, status, description, .. } if description.is_empty() => format!("{name} is now {status}"),
        FriendChange::StatusChanged { name, status, description, .. } => format!("{name} is now {status}: {description}"),
        FriendChange::Added { name, .. } => format!("{name} is now your friend"),
        FriendChange::Removed { name, .. } => format!("{name} is no longer your friend"),
    }
}

/// A location in words, without the world name (which may not be known yet).
fn place_word(location: &str) -> String {
    match location {
        "private" => "in a private world".into(),
        "traveling" => "traveling".into(),
        "offline" | "" => "on the website".into(),
        loc => match vrclc_core::Location::parse(loc) {
            Some(l) => {
                let access = l.access.to_string();
                let article = if access.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
                format!("in {article} {access} instance")
            }
            None => "in game".into(),
        },
    }
}

fn show_friends(ui: &MainWindow, list: &[FriendView]) {
    let in_game = list.iter().filter(|v| matches!(v.friend.presence, Presence::InGame { .. })).count();
    let website = list.iter().filter(|v| v.friend.presence == Presence::Website).count();
    ui.set_friends_summary(format!("{} friends · {in_game} in game · {website} on the website", list.len()).into());
    let rows: Vec<FriendRow> = list
        .iter()
        .map(|v| {
            let f = &v.friend;
            let (place, status, in_game) = match &f.presence {
                Presence::InGame { location } => {
                    let place = match (&v.world_name, location.as_str()) {
                        (_, "private") => "In a private world".to_string(),
                        (_, "traveling") => "Traveling".to_string(),
                        (Some(world), loc) => match vrclc_core::Location::parse(loc) {
                            Some(l) => format!("{world} ({})", l.access),
                            None => world.clone(),
                        },
                        (None, loc) => format!("In game, {}", place_word(loc).trim_start_matches("in ").trim_start_matches("an ").trim_start_matches("a ")),
                    };
                    (place, f.user.status.clone(), true)
                }
                Presence::Website => ("On the website".to_string(), f.user.status.clone(), false),
                Presence::Offline => ("Offline".to_string(), "offline".to_string(), false),
            };
            FriendRow {
                name: f.user.display_name.clone().into(),
                status: status.into(),
                place: place.into(),
                note: f.user.status_description.clone().into(),
                in_game,
            }
        })
        .collect();
    ui.set_friends(ModelRc::new(VecModel::from(rows)));
}
