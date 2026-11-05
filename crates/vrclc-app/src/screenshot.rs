//! `vrc-lc --screenshot out.png [--tab N] [--dark]` draws the window offscreen with
//! sample data and saves it as a PNG. It's a developer tool for checking layouts: it opens
//! no window, reads no logs, and never signs in.

use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, VecModel};

use crate::{EventRow, FriendRow, MainWindow, PlayerRow};

struct OffscreenPlatform {
    window: Rc<MinimalSoftwareWindow>,
}

impl Platform for OffscreenPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
}

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let path = args.first().ok_or("usage: vrc-lc --screenshot out.png [--tab N] [--dark]")?;
    let tab: i32 = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(0);
    let dark = args.iter().any(|a| a == "--dark");
    let account_state: i32 = args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(2);

    let (w, h) = (820u32, 560u32);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(OffscreenPlatform { window: window.clone() })).map_err(|e| format!("{e:?}"))?;
    window.set_size(PhysicalSize::new(w, h));

    let ui = MainWindow::new()?;
    fill_sample(&ui);
    ui.set_current_tab(tab);
    ui.set_account_state(account_state);
    ui.set_theme_index(if dark { 2 } else { 1 });
    ui.invoke_apply_theme();
    ui.show()?;

    let mut buffer = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
    slint::platform::update_timers_and_animations();
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, w as usize);
    });

    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    let bytes: Vec<u8> = buffer.iter().flat_map(|p| [p.red, p.green, p.blue, p.alpha]).collect();
    writer.write_image_data(&bytes)?;
    Ok(())
}

/// Made-up data so every tab has something to show.
fn fill_sample(ui: &MainWindow) {
    ui.set_world_name("Sample World".into());
    ui.set_instance_details("Friends+ instance #12345, region eu, joined 2026-11-04 21:05".into());
    let players = ["Sample Player", "Another Person", "Third Example"];
    ui.set_players_title(format!("Players here ({})", players.len()).into());
    ui.set_players(ModelRc::new(VecModel::from(
        players.iter().map(|n| PlayerRow { name: (*n).into(), since: "21:05".into() }).collect::<Vec<_>>(),
    )));
    ui.set_events(ModelRc::new(VecModel::from(vec![
        EventRow { time: "21:06".into(), text: "Third Example joined".into() },
        EventRow { time: "21:05".into(), text: "World: Sample World".into() },
        EventRow { time: "21:05".into(), text: "Joined an instance (Friends+)".into() },
    ])));
    ui.set_friends_summary("4 friends · 2 in game · 1 on the website".into());
    let friend = |name: &str, status: &str, place: &str, note: &str, in_game: bool| FriendRow {
        name: name.into(),
        status: status.into(),
        place: place.into(),
        note: note.into(),
        in_game,
    };
    ui.set_friends(ModelRc::new(VecModel::from(vec![
        friend("Example Friend", "join me", "Sample World (Public)", "come hang out", true),
        friend("Busy Bee", "busy", "In a private world", "", true),
        friend("Web Watcher", "active", "On the website", "", false),
        friend("Sleepy", "offline", "Offline", "", false),
    ])));
    ui.set_feed(ModelRc::new(VecModel::from(vec![
        EventRow { time: "21:10".into(), text: "Example Friend invited you to Sample World".into() },
        EventRow { time: "21:02".into(), text: "Busy Bee is now in an Invite+ instance".into() },
        EventRow { time: "20:58".into(), text: "Sleepy went offline".into() },
    ])));
    ui.set_friend_log(ModelRc::new(VecModel::from(vec![
        EventRow { time: "Nov 4".into(), text: "Old Name is now called New Name".into() },
        EventRow { time: "Nov 2".into(), text: "Example Friend: User → Known User".into() },
        EventRow { time: "Oct 30".into(), text: "Busy Bee became your friend".into() },
    ])));
    ui.set_signed_in_name("Sample User".into());
    ui.set_sign_in_storage("your system keyring".into());
    ui.set_two_factor_options(ModelRc::new(VecModel::from(vec!["Authenticator app".into(), "Recovery code".into()])));
    ui.set_status("VRChat is running · reading output_log_2026-11-04_21-03-26.txt".into());
}
