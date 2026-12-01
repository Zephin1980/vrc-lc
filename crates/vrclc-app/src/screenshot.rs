//! `vrc-lc --screenshot out.png [--tab N] [--dark] [--profile] [--account 0-3]` draws the window offscreen with
//! sample data and saves it as a PNG. It's a developer tool for checking layouts: it opens
//! no window, reads no logs, and never signs in.

use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, SharedString, VecModel};

use crate::{StatusLight, AvatarView, EventRow, FriendRow, GroupView, MainWindow, MessageRow, NoticeRow, PlayerRow, ProfileView, ResultRow, RichRow, WorldView};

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
    // `--page feed` picks a page by name; `--tab N` maps the old tab numbers.
    let page = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| {
        ["players", "feed", "search", "fav-friends", "groups", "my-avatars", "screenshots", "feed", "settings", "settings"]
            .get(tab.max(0) as usize)
            .unwrap_or(&"feed")
            .to_string()
    });
    let collapsed = args.iter().any(|a| a == "--collapsed");
    let zoom: f32 = args.iter().position(|a| a == "--zoom").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(1.0);
    let dark = args.iter().any(|a| a == "--dark");
    let with_profile = args.iter().any(|a| a == "--profile");
    let with_world = args.iter().any(|a| a == "--world");
    let with_group = args.iter().any(|a| a == "--group");
    let with_avatar = args.iter().any(|a| a == "--avatar");
    let account_state: i32 = args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(2);

    let h: u32 = args.iter().position(|a| a == "--height").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(840);
    let w: u32 = args.iter().position(|a| a == "--width").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(1360);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(OffscreenPlatform { window: window.clone() })).map_err(|e| format!("{e:?}"))?;
    window.set_size(PhysicalSize::new(w, h));

    let ui = MainWindow::new()?;
    fill_sample(&ui);
    if with_group {
        let rows = |v: Vec<(&str, &str)>| ModelRc::new(VecModel::from(v.into_iter().map(|(t, d)| ResultRow { title: t.into(), detail: d.into() }).collect::<Vec<_>>()));
        let people = |v: Vec<(&str, &str, u8)>, action: &str| {
            ModelRc::new(VecModel::from(v.into_iter().map(|(t, d, hue)| person(t, d, "", hue, action)).collect::<Vec<_>>()))
        };
        ui.set_group(GroupView {
            open: true,
            name: "Example Club".into(),
            code: "CLUB.1234".into(),
            stats: "1,042 members · 57 online now".into(),
            description: "A made-up group for the screenshot. Movie nights every Friday.".into(),
            representing: false,
            posts: rows(vec![("Nov 1 · Movie night", "Friday at 8, the usual cabin")]),
            members: people(vec![("Example Friend", "Joined Jan 1, 2026", 140), ("Sleepy", "Joined Mar 3, 2026", 0)], ""),
            more_members: true,
            can_moderate: true,
            bans: people(vec![("Rule Breaker", "Banned Oct 2, 2026", 30)], "Unban"),
            banner: sample_picture(640, 200, 90),
            has_banner: true,
            icon: round_sample(200),
            has_icon: true,
            facts: "Public group · anyone can join · created Mar 2, 2021 · speaks English".into(),
            rules: "Be kind.".into(),
            links: ModelRc::new(VecModel::from(vec![SharedString::from("https://example.com/club")])),
        });
    }
    if with_world {
        ui.set_world(WorldView {
            open: true,
            name: "Example Cabin".into(),
            author: "Someone".into(),
            stats: "capacity 16 · 48210 visits · 1203 favorites".into(),
            description: "A made-up world for the screenshot: a warm cabin with a fireplace and a lake view.".into(),
            instances: ModelRc::new(VecModel::from(vec![
                ResultRow { title: "#12345 · Europe".into(), detail: "5 of 16 people".into() },
                ResultRow { title: "#777 · US West".into(), detail: "1 of 16 people".into() },
            ])),
            signed_in: true,
            is_favorite: true,
            picture: sample_picture(640, 360, 60),
            has_picture: true,
            facts: "Published Mar 2, 2023 · Updated Nov 1, 2026 · PC, Android".into(),
            badge: "".into(),
            tags: "cozy · chill · music".into(),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Worlds 1 (12)"), SharedString::from("Chill (3)")])),
            fav_index: 1,
        });
        ui.set_detail_kind(2);
    }
    if with_avatar {
        ui.set_avatar(AvatarView {
            name: "Example Avatar".into(),
            author: "Someone Else".into(),
            description: "A made-up avatar for the screenshot.".into(),
            picture: sample_picture(400, 300, 180),
            has_picture: true,
            facts: "Public · version 12 · updated Nov 1, 2026".into(),
            platforms: "PC (Good), Android (Poor)".into(),
            tags: "fox · cute".into(),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Avatars 1 (40)")])),
            fav_index: 0,
        });
        ui.set_detail_kind(3);
    }
    if with_profile {
        ui.set_detail_kind(1);
        ui.set_profile(ProfileView {
            open: true,
            name: "Example Friend".into(),
            status: "join me".into(),
            status_label: "Join Me".into(),
            status_note: "come hang out".into(),
            trust: "Known User".into(),
            place: "Sample World (Public)".into(),
            bio: "Made-up profile text for the screenshot. Likes cozy worlds and long talks.".into(),
            met: "In the same instance as you 3 times, last on Nov 4, 2026".into(),
            my_note: "met at the cabin".into(),
            is_friend: tab != 2,
            can_join: true,
            can_invite: true,
            can_request: true,
            is_favorite: false,
            // Made-up evenings, busiest on Friday.
            heat: ModelRc::new(VecModel::from((0..168).map(|i| { let (d, h) = (i / 24, i % 24); if (19..=23).contains(&h) { 30 + d * 8 + (h - 19) * 5 } else { 0 } }).collect::<Vec<i32>>())),
            peak: "Most often online on Sundays around 23:00".into(),
            picture: sample_picture(320, 180, 140),
            has_picture: true,
            pronouns: "they/them".into(),
            languages: "English, Japanese".into(),
            facts: "Joined Mar 4, 2021 · Plays on PC".into(),
            links: ModelRc::new(VecModel::from(vec![slint::SharedString::from("https://example.com/my-page")])),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Besties (4)")])),
            fav_index: 1,
        });
    }
    ui.set_page(page.into());
    ui.set_menu_collapsed(collapsed);
    if zoom != 1.0 {
        ui.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: zoom });
        ui.set_zoom_text(format!("Zoom {:.0}%", zoom * 100.0).into());
    }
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
    let light = |label: &str, state: i32, tip: &str| StatusLight { label: label.into(), state, tooltip: tip.into(), graph: ModelRc::default(), extra: "".into() };
    let mut live = light("Live", 1, "Connected since 17:02 · 3 events in the last minute");
    live.graph = ModelRc::new(VecModel::from(vec![0.1f32, 0.0, 0.4, 0.2, 0.0, 0.9, 0.3, 0.0, 0.1, 0.5]));
    live.extra = "3 avg/min".into();
    ui.set_status_lights(ModelRc::new(VecModel::from(vec![
        light("SteamVR", 0, "SteamVR isn't running"),
        light("Game 2m", 1, "VRChat has been running for 2 minutes"),
        light("Servers", 1, "VRChat's API answered 4 s ago"),
        live,
        light("Overlay", 2, "Waiting for the headset to connect"),
        light("Discord", 0, "Rich Presence is off"),
        light("Log", 1, "Reading output_log_2026-11-30_17-00-01.txt · last event 17:58"),
    ])));
    ui.set_now_playing("https://www.example.com/stream/sample-dj-set".into());
    ui.set_local_time("17:59 UTC-8".into());
    ui.set_utc_time("01:59 UTC".into());
    ui.set_uptime("Uptime 00:21:46".into());
    ui.set_unread(2);
    ui.set_friends_tab_title("Friends (4/6)".into());
    ui.set_groups_tab_title("Groups (2)".into());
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
    ui.set_friends_summary("6 friends · 4 in VRChat · 1 on another platform".into());
    let header = |key: &str, title: &str, count: i32, collapsed: bool| FriendRow {
        header: true,
        key: key.into(),
        name: title.into(),
        count,
        collapsed,
        ..Default::default()
    };
    let friend = |name: &str, status: &str, place: &str, note: &str, in_game: bool, hue: u8| FriendRow {
        name: name.into(),
        initial: name[..1].into(),
        status: status.into(),
        place: place.into(),
        note: note.into(),
        in_game,
        has_icon: hue > 0,
        icon: if hue > 0 { round_sample(hue) } else { Default::default() },
        ..Default::default()
    };
    ui.set_friends(ModelRc::new(VecModel::from(vec![
        header("me", "ME", 1, false),
        friend("Sample User", "active", "Sample World · Friends+", "", true, 90),
        header("fav:group_0", "BESTIES (1/150)", 1, false),
        friend("Example Friend", "join me", "Sample World (Public)", "come hang out", true, 140),
        header("status:join me", "JOIN ME (1)", 1, false),
        friend("Bluebird", "join me", "Cozy Cabin (Friends+)", "", true, 0),
        header("status:active", "ONLINE (1)", 1, false),
        friend("Green Thumb", "active", "In a private world", "", true, 60),
        header("status:ask me", "ASK ME (2)", 2, true),
        header("status:busy", "DO NOT DISTURB (1)", 1, false),
        friend("Busy Bee", "busy", "In a private world", "working", true, 200),
        header("elsewhere", "ACTIVE (1)", 1, false),
        friend("Web Watcher", "active", "Website", "", false, 0),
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
    ui.set_people(ModelRc::new(VecModel::from(vec![
        person("Example Person", "Known User · Friend", "", 140, ""),
        person("Example Stranger", "User · building worlds", "", 0, ""),
    ])));
    ui.set_worlds(ModelRc::new(VecModel::from(vec![
        thing("Example Cabin", "by Someone · 12 people now · capacity 32", 60, ""),
        thing("Neon Plaza", "by Builder · Labs · 3 people now · capacity 40", 220, ""),
    ])));
    ui.set_notices(ModelRc::new(VecModel::from(vec![
        NoticeRow { time: "21:12".into(), text: "Example Stranger sent you a friend request".into(), can_accept: true },
        NoticeRow { time: "21:10".into(), text: "Example Friend invited you to Sample World".into(), can_accept: false },
    ])));
    ui.set_presets(ModelRc::new(VecModel::from(vec![SharedString::from("Ask Me · editing worlds"), SharedString::from("Join Me")])));
    ui.set_status_index(2);
    ui.set_status_text("editing worlds".into());
    let header = |title: &str, count: &str, collapsed: bool| RichRow { header: true, key: title.into(), title: title.into(), count: count.into(), collapsed, ..Default::default() };
    ui.set_fav_friends(ModelRc::new(VecModel::from(vec![
        header("Besties", "2", false),
        person("Example Friend", "Sample World (Public)", "join me", 140, ""),
        person("Sleepy", "Offline", "offline", 0, ""),
        header("Group 2", "5", true),
    ])));
    ui.set_fav_worlds(ModelRc::new(VecModel::from(vec![
        header("Worlds 1", "2", false),
        thing("Example Cabin", "by Someone · 12 people now", 60, ""),
        thing("Neon Plaza", "by Builder · 3 people now", 220, ""),
        header("Chill", "0", false),
    ])));
    ui.set_fav_friends_title("Friends (7)".into());
    ui.set_fav_worlds_title("Worlds (2)".into());
    ui.set_my_avatars(ModelRc::new(VecModel::from(vec![thing("Example Avatar", "Private", 180, "Use")])));
    ui.set_fav_avatars(ModelRc::new(VecModel::from(vec![header("Avatars 1", "1", false), thing("Borrowed Look", "by Someone Else", 30, "Use")])));
    ui.set_my_groups(ModelRc::new(VecModel::from(vec![
        person("Example Club", "CLUB.1234 · 1,042 members · on your profile", "", 200, ""),
        person("Builders Guild", "BUILD.0042 · 310 members", "", 0, ""),
    ])));
    let msgs = vec![
        MessageRow { slot: 0, text: "Come hang out!".into(), can_edit: true, note: "".into() },
        MessageRow { slot: 1, text: "Movie night, join us".into(), can_edit: false, note: "in 42 min".into() },
    ];
    ui.set_invite_messages(ModelRc::new(VecModel::from(msgs)));
    ui.set_invite_message_options(ModelRc::new(VecModel::from(vec![SharedString::from("No message"), SharedString::from("Come hang out!")])));
    ui.set_request_message_options(ModelRc::new(VecModel::from(vec![SharedString::from("No message")])));
    ui.set_shots(ModelRc::new(VecModel::from(vec![
        ResultRow { title: "Example Cabin".into(), detail: "Nov 4, 2026 21:51 · Example Friend, Sleepy and 5 more".into() },
        ResultRow { title: "Sample World".into(), detail: "Nov 3, 2026 09:30 · Busy Bee".into() },
    ])));
    // A made-up picture: a simple gradient.
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 180);
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 320 * 255 / 320) as u8, (i / 320 * 255 / 180) as u8);
        *p = slint::Rgba8Pixel { r: 40 + x / 2, g: 70 + y / 2, b: 140, a: 255 };
    }
    ui.set_shot_preview(slint::Image::from_rgba8(px));
    ui.set_shot_title("Example Cabin · Nov 4, 2026 21:51".into());
    ui.set_shot_detail("There: Example Friend, Sleepy, Another Person, Third Example, Busy Bee, Web Watcher, Sample User".into());
    ui.set_shot_has_preview(true);
    ui.set_vrchat_backups(ModelRc::new(VecModel::from(vec![ResultRow { title: "Saved 2026-11-05 10:00:00".into(), detail: "526 settings".into() }])));
    ui.set_vrchat_closed(true);
    ui.set_signed_in_name("Sample User".into());
    ui.set_sign_in_storage("your system keyring".into());
    ui.set_two_factor_options(ModelRc::new(VecModel::from(vec!["Authenticator app".into(), "Recovery code".into()])));
    ui.set_status("VRChat is running · reading output_log_2026-11-04_21-03-26.txt".into());
}

/// A made-up gradient picture.
fn sample_picture(w: u32, h: u32, hue: u8) -> slint::Image {
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let width = px.width();
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % width) as u8, (i as u32 / width) as u8);
        *p = slint::Rgba8Pixel { r: hue.wrapping_add(x / 3), g: 90u8.wrapping_add(y / 2), b: 255 - hue / 2, a: 255 };
    }
    slint::Image::from_rgba8(px)
}

fn round_sample(hue: u8) -> slint::Image {
    let img = sample_picture(64, 64, hue);
    let buf = img.to_rgba8().expect("made from pixels");
    let bytes: Vec<u8> = buf.as_slice().iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect();
    crate::account_ui::round_icon(&bytes, 64, 64)
}

fn person(name: &str, detail: &str, status: &str, hue: u8, action: &str) -> RichRow {
    RichRow {
        title: name.into(),
        detail: detail.into(),
        round: true,
        status: status.into(),
        initial: name[..1].into(),
        has_picture: hue > 0,
        picture: if hue > 0 { round_sample(hue) } else { Default::default() },
        action: action.into(),
        ..Default::default()
    }
}

fn thing(name: &str, detail: &str, hue: u8, action: &str) -> RichRow {
    RichRow { title: name.into(), detail: detail.into(), has_picture: true, picture: sample_picture(128, 96, hue), action: action.into(), ..Default::default() }
}
