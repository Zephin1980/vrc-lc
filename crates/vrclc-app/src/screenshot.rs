//! `vrc-lc --screenshot out.png [--tab N] [--dark] [--profile] [--account 0-3]` draws the window offscreen with
//! sample data and saves it as a PNG. It's a developer tool for checking layouts: it opens
//! no window, reads no logs, and never signs in.

use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, SharedString, VecModel};

use crate::{Chip, Details, MyStatus, InfoPair, InstanceRow, JsonRow, Tile, StatusLight, AvatarView, EventRow, FriendRow, GroupView, MainWindow, MessageRow, NoticeRow, PlayerRow, ProfileView, ResultRow, RichRow, WorldView};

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
    fill_pages(&ui);
    let g = ui.global::<Details>();
    let pairs = |v: &[(&str, &str)]| ModelRc::new(VecModel::from(v.iter().map(|(l, x)| InfoPair { label: (*l).into(), value: (*x).into() }).collect::<Vec<_>>()));
    let chips = |v: &[(&str, u32, i32)]| {
        ModelRc::new(VecModel::from(
            v.iter().map(|(t, c, i)| Chip { text: (*t).into(), color: slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, *c as u8), icon: *i }).collect::<Vec<_>>(),
        ))
    };
    let tile = |title: &str, detail: &str, hue: u8, round: bool, status: &str, col: i32, row: i32| Tile {
        title: title.into(),
        detail: detail.into(),
        has_picture: hue > 0,
        picture: if hue > 0 { if round { round_sample(hue) } else { sample_picture(96, 72, hue) } } else { Default::default() },
        round,
        status: status.into(),
        initial: title[..1].into(),
        col,
        row,
        ..Default::default()
    };
    let json = |rows: &[(i32, &str, &str, i32, bool)]| {
        ModelRc::new(VecModel::from(
            rows.iter().map(|(d, k, v, kind, f)| JsonRow { depth: *d, key: (*k).into(), value: (*v).into(), kind: *kind, foldable: *f, comma: *d > 0 && *kind != 3, ..Default::default() }).collect::<Vec<_>>(),
        ))
    };
    let tabs = |names: &[&str], ids: &[i32]| {
        g.set_tab_names(ModelRc::new(VecModel::from(names.iter().map(|n| SharedString::from(*n)).collect::<Vec<_>>())));
        g.set_tab_ids(ModelRc::new(VecModel::from(ids.to_vec())));
    };
    let detail_tab: i32 = args.iter().position(|a| a == "--detail-tab").and_then(|i| args.get(i + 1)).and_then(|t| t.parse().ok()).unwrap_or(0);
    g.set_tab(detail_tab);
    if args.iter().any(|a| a == "--dock") {
        g.set_dock(2);
    }
    if with_group {
        g.set_kind(4);
        g.set_crumbs(ModelRc::new(VecModel::from(vec![SharedString::from("Sample User"), SharedString::from("Example Club")])));
        tabs(&["Group", "Info", "Posts", "Events", "Members", "Photos", "Moderation", "Manage", "JSON"], &[-1, 0, 1, 8, 2, 3, 4, 9, 7]);
        // The group admin parts (UI-DET-GROUP-ADMIN-01), as the owner sees them.
        let ga = ui.global::<crate::GroupAdmin>();
        for set in [crate::GroupAdmin::set_can_info, crate::GroupAdmin::set_can_announce, crate::GroupAdmin::set_can_events, crate::GroupAdmin::set_can_roles, crate::GroupAdmin::set_can_assign, crate::GroupAdmin::set_can_kick, crate::GroupAdmin::set_can_requests] {
            set(&ga, true);
        }
        ga.set_name("Example Club".into());
        ga.set_description("A made-up group for the screenshot. Movie nights every Friday.".into());
        ga.set_rules("Be kind.".into());
        ga.set_link1("https://example.com/club".into());
        ga.set_languages("eng".into());
        ga.set_has_announcement(true);
        ga.set_event_date("2026-12-12".into());
        ga.set_event_start("20:00".into());
        ga.set_event_end("22:00".into());
        ga.set_categories(ModelRc::new(VecModel::from(vrclc_core::api::EVENT_CATEGORIES.iter().map(|(_, l)| SharedString::from(*l)).collect::<Vec<_>>())));
        ga.set_events(ModelRc::new(VecModel::from(vec![crate::GroupEventRow {
            title: "Movie Night".into(),
            when: "Fri Dec 12, 8:00 PM – 10:00 PM".into(),
            detail: "Film & media · Group members · 14 interested".into(),
            description: "A made-up event for the screenshot.".into(),
        }])));
        ga.set_roles(ModelRc::new(VecModel::from(vec![
            crate::RoleRow { name: "Founder".into(), detail: "every permission".into(), locked: true },
            crate::RoleRow { name: "Host".into(), detail: "6 permissions · self-assignable".into(), locked: false },
            crate::RoleRow { name: "Member".into(), detail: "3 permissions · everyone".into(), locked: true },
        ])));
        ga.set_requests(ModelRc::new(VecModel::from(vec![crate::RichRow { title: "Sleepy".into(), round: true, ..Default::default() }])));
        if args.iter().any(|a| a == "--role-editor") {
            ga.set_role_index(1);
            ga.set_role_name("Host".into());
            ga.set_role_self(true);
            ga.set_role_permissions(ModelRc::new(VecModel::from(
                vrclc_core::api::GROUP_PERMISSIONS.iter().enumerate().map(|(i, (_, l))| crate::CheckRow { label: (*l).into(), on: i < 6, enabled: true }).collect::<Vec<_>>(),
            )));
            ga.set_role_open(true);
        }
        if args.iter().any(|a| a == "--member-editor") {
            ga.set_member_name("SLEEPY".into());
            ga.set_member_roles(ModelRc::new(VecModel::from(vec![
                crate::CheckRow { label: "Founder".into(), on: false, enabled: false },
                crate::CheckRow { label: "Host".into(), on: true, enabled: true },
                crate::CheckRow { label: "Member".into(), on: true, enabled: false },
            ])));
            ga.set_member_open(true);
        }
        g.set_group(GroupView {
            open: true,
            name: "Example Club".into(),
            code: "CLUB.1234".into(),
            description: "A made-up group for the screenshot. Movie nights every Friday.".into(),
            members: ModelRc::new(VecModel::from(vec![person("Example Friend", "Joined Jan 1, 2026", "", 140, "Manage"), person("Sleepy", "Joined Mar 3, 2026", "", 0, "Manage")])),
            can_moderate: true,
            join_label: if args.iter().any(|a| a == "--join") { "Join group".into() } else { "Leave group".into() },
            join_action: if args.iter().any(|a| a == "--join") { 1 } else { 2 },
            is_member: !args.iter().any(|a| a == "--join"),
            banner: sample_picture(640, 200, 90),
            has_banner: true,
            icon: round_sample(200),
            has_icon: true,
            rules: "Be kind.".into(),
            links: ModelRc::new(VecModel::from(vec![SharedString::from("https://example.com/club")])),
            owner: "Sample User".into(),
            is_owner: true,
            chips: chips(&[("Public", 0xe5e7eb, 4), ("Open", 0xe5e7eb, 0), ("Joined", 0x4ade80, 0), ("English", 0xa0a0ab, 0)]),
            info: pairs(&[("Short code", "CLUB.1234"), ("Members", "1,042"), ("Online members", "57"), ("Created", "4 years, 3 months")]),
            local: pairs(&[("Last visited", "2 days ago"), ("Join count", "12")]),
            member: pairs(&[("Visibility", "Everyone"), ("Joined at", "4 years"), ("Roles", "Founder, Host")]),
            announcement: "Movie night this Friday at 8!".into(),
            ..Default::default()
        });
    }
    if with_world {
        g.set_kind(2);
        g.set_crumbs(ModelRc::new(VecModel::from(vec![SharedString::from("Example Friend"), SharedString::from("Example Cabin")])));
        tabs(&["World", "Instances", "JSON"], &[-1, 0, 7]);
        let people = ModelRc::new(VecModel::from(vec![tile("Example Friend", "2m", 140, true, "join me", 0, 0), tile("Bluebird", "15m", 0, true, "active", 1, 0)]));
        g.set_world(WorldView {
            open: true,
            name: "Example Cabin".into(),
            author: "Someone".into(),
            description: "A made-up world for the screenshot: a warm cabin with a fireplace and a lake view.".into(),
            signed_in: true,
            is_favorite: true,
            picture: sample_picture(640, 360, 60),
            has_picture: true,
            tags: "cozy, chill, music".into(),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Worlds 1 (12)")])),
            fav_index: 1,
            release: "Public".into(),
            sizes: chips(&[("95.96 MB", 0x60a5fa, 1), ("88.51 MB", 0x4ade80, 2)]),
            info: pairs(&[("Created", "2 years, 8 months"), ("Last updated", "2 hours ago"), ("Capacity", "40 (80)"), ("Visits", "48,210"), ("Favorites", "1,203")]),
            local: pairs(&[("Last visited", "3 days ago"), ("Visit count", "40"), ("Time spent", "1 day")]),
            public_count: 66,
            private_count: 38,
            rich_instances: ModelRc::new(VecModel::from(vec![
                InstanceRow { region: "US".into(), title: "Group Public · #Movie Night (Example Club)".into(), detail: "14/80".into(), people, rows: 1, age_gate: true },
                InstanceRow { region: "EU".into(), title: "Public · #12345".into(), detail: "5/80".into(), ..Default::default() },
            ])),
            json: json(&[(0, "", "{", 3, true), (1, "id", "\"wrld_sample\"", 0, false), (1, "capacity", "80", 1, false), (1, "featured", "false", 2, false), (1, "tags", "[…]", 5, true), (0, "", "}", 4, false)]),
            ..Default::default()
        });
    }
    if with_avatar {
        g.set_kind(3);
        g.set_crumbs(ModelRc::new(VecModel::from(vec![SharedString::from("Example Avatar")])));
        tabs(&["Avatar", "Info", "JSON"], &[-1, 0, 7]);
        g.set_avatar(AvatarView {
            name: "Example Avatar".into(),
            author: "Someone Else".into(),
            description: "A made-up avatar for the screenshot.".into(),
            picture: sample_picture(400, 300, 180),
            has_picture: true,
            platforms: "PC (Good), Android (Poor)".into(),
            tags: "fox, cute".into(),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Avatars 1 (40)")])),
            fav_index: 0,
            info: pairs(&[("Release", "Public"), ("Version", "12"), ("Uploaded", "Mar 2, 2024"), ("Updated", "3 days ago")]),
            ..Default::default()
        });
    }
    if args.iter().any(|a| a == "--status-editor") {
        ui.invoke_open_status_editor();
    }
    if args.iter().any(|a| a == "--viewer") {
        g.set_viewer_title("Example Friend · banner".into());
        g.set_viewer_image(sample_picture(1200, 675, 150));
        g.set_viewer_has_image(true);
        g.set_viewer_open(true);
    }
    if with_profile {
        g.set_kind(1);
        g.set_crumbs(ModelRc::new(VecModel::from(vec![SharedString::from("Example Friend")])));
        tabs(&["Profile", "Info", "Mutual Friends", "Groups", "Worlds", "Favorite Worlds", "Avatars", "Activity", "JSON"], &[-1, 0, 1, 2, 3, 4, 5, 6, 7]);
        let heat: Vec<i32> = (0..168).map(|i| { let (d, h) = (i / 24, i % 24); if (19..=23).contains(&h) { 30 + d * 8 + (h - 19) * 5 } else { 0 } }).collect();
        let overlap: Vec<i32> = heat.iter().enumerate().map(|(i, v)| if i % 24 > 20 { *v } else { 0 }).collect();
        g.set_profile(ProfileView {
            open: true,
            name: "Example Friend".into(),
            status: "join me".into(),
            status_label: "Join Me".into(),
            status_note: "come hang out".into(),
            trust: "Trusted User".into(),
            bio: if args.iter().any(|a| a == "--long-bio") { "Line one of a made-up bio.\nLine two.\n\nA longer paragraph that keeps going so it wraps across the card more than once, like real bios often do.\n~ signed".into() } else { "Made-up profile text for the screenshot. Likes cozy worlds and long talks.".into() },
            my_note: "met at the cabin".into(),
            is_friend: true,
            can_join: true,
            can_invite: true,
            can_request: true,
            heat: ModelRc::new(VecModel::from(heat)),
            peak: "From the times VRC-LC was running.".into(),
            pronouns: "they/them".into(),
            links: ModelRc::new(VecModel::from(vec![SharedString::from("https://example.com/my-page")])),
            socials: ModelRc::new(VecModel::from(
                ["https://x.com/example", "https://youtube.com/@example", "https://twitch.tv/example", "https://discord.gg/example", "https://bsky.app/profile/example", "https://ko-fi.com/example", "https://booth.pm/example", "https://example.com/my-page"]
                    .iter()
                    .map(|u| crate::details_ui::social_link(u))
                    .collect::<Vec<_>>(),
            )),
            fav_groups: ModelRc::new(VecModel::from(vec![SharedString::from("Not a favorite"), SharedString::from("Besties (4/150)")])),
            fav_index: 1,
            banner: sample_picture(640, 260, 140),
            has_banner: true,
            icon: round_sample(140),
            has_icon: true,
            initial: "E".into(),
            chips: chips(&[("Trusted User", 0xa78bfa, 6), ("18+", 0x60a5fa, 3), ("PC", 0x60a5fa, 1)]),
            language_list: ModelRc::new(VecModel::from(vec![SharedString::from("English (eng)"), SharedString::from("Japanese (jpn)")])),
            avatar_name: "—".into(),
            avatar_detail: "VRChat doesn't say which avatar others wear".into(),
            avatar_picture: sample_picture(120, 90, 30),
            has_avatar_picture: true,
            has_group: true,
            group_name: "Example Club".into(),
            group_detail: "CLUB.1234 · 1,042 members".into(),
            group_owner: true,
            group_icon: round_sample(200),
            has_group_icon: true,
            group_banner: sample_picture(400, 100, 90),
            has_group_banner: true,
            inst_has: true,
            inst_world: "Example Cabin".into(),
            inst_picture: sample_picture(160, 90, 60),
            inst_has_picture: true,
            inst_access: "US · Group · #12345".into(),
            inst_group: "Example Group".into(),
            inst_players: "7/16 · 2 friends".into(),
            inst_people: ModelRc::new(VecModel::from(vec![tile("Bluebird", "", 0, true, "active", 0, 0), tile("Green Thumb", "building", 60, true, "join me", 1, 0)])),
            inst_rows: 1,
            vrchat_note: "".into(),
            stats: pairs(&[("Online for", "21 mins"), ("Last seen with you", "2 days ago"), ("Friended", "1 year, 9 months ago"), ("Time together", "3 hours"), ("Join count", "20")]),
            info: pairs(&[("Last activity", "1 min ago"), ("Date joined", "3 years"), ("Avatar cloning", "Enabled")]),
            tab_tiles: ModelRc::new(VecModel::from(vec![
                Tile { header: true, title: "Own Groups (1)".into(), row: 0, ..Default::default() },
                tile("Example Club", "1,042 members", 200, true, "", 0, 1),
                Tile { header: true, title: "Groups (4)".into(), row: 2, ..Default::default() },
                tile("Builders Guild", "310 members", 60, true, "", 0, 3),
                tile("Night Owls", "88 members", 0, true, "", 1, 3),
                tile("Movie Fans", "2,410 members", 140, true, "", 2, 3),
                tile("Quiet Corner", "12 members", 30, true, "", 0, 4),
            ])),
            tab_rows: 5,
            tab_total: "Total 5".into(),
            json: json(&[(0, "", "{", 3, true), (1, "displayName", "\"Example Friend\"", 0, false), (1, "ageVerified", "true", 2, false), (1, "badges", "[…]", 5, true), (1, "friendKey", "\"\"", 0, false), (0, "", "}", 4, false)]),
            period_index: 1,
            active_text: "Most active day: Sunday · Peak hours: 20:00–00:00".into(),
            has_overlap: true,
            overlap: ModelRc::new(VecModel::from(overlap)),
            overlap_text: "Peak overlap: Sunday, 22:00–23:00".into(),
            overlap_pct: 0.26,
            is_me: args.iter().any(|a| a == "--me"),
            own_cloning: true,
            own_booping: true,
            own_mutuals: true,
            edit_pronouns: "they/them".into(),
            edit_bio: "Made-up profile text for the screenshot.".into(),
            edit_link1: "https://example.com/my-page".into(),
            edit_languages: "eng jpn".into(),
            home_world: "Example Cabin".into(),
            ..Default::default()
        });
    }
    ui.set_page(page.clone().into());
    ui.set_scroll_to_end(args.iter().any(|a| a == "--end"));
    if args.iter().any(|a| a == "--dots") {
        ui.set_new_pages(crate::NewPages { feed: true, gamelog: true, social_log: true, notifications: true, screenshots: true });
    }
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let look = vrclc_core::settings::LookSettings {
        accent: arg("--accent").unwrap_or_default(),
        background: arg("--background").and_then(|b| b.parse().ok()).unwrap_or(0),
        corners: arg("--corners").and_then(|b| b.parse().ok()).unwrap_or(0),
    };
    crate::shell_ui::apply_look(&ui, &look);
    if args.iter().any(|a| a == "--limits") {
        // What the window tells the desktop it may be sized to (min/max), per direction.
        use slint::private_unstable_api::re_exports::{ItemTreeRc, Orientation, WindowInner};
        let c = WindowInner::from_pub(ui.window()).component();
        let c = ItemTreeRc::borrow_pin(&c);
        for (name, o) in [("width", Orientation::Horizontal), ("height", Orientation::Vertical)] {
            let l = c.as_ref().layout_info(o);
            println!("limits {page} {name}: min {} max {}", l.min, l.max);
        }
    }
    ui.set_menu_collapsed(collapsed);
    if zoom != 1.0 {
        ui.window().dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: zoom });
        ui.set_zoom_text(format!("Zoom {:.0}%", zoom * 100.0).into());
    }
    ui.set_account_state(account_state);
    ui.set_theme_index(if dark { 2 } else { 1 });
    ui.invoke_apply_theme();
    ui.show()?;

    // `--drag x1,y1,x2,y2`: press at the first point and move to the second without
    // letting go, to see a column being resized or moved.
    if let Some(d) = args.iter().position(|a| a == "--drag").and_then(|i| args.get(i + 1)) {
        let v: Vec<f32> = d.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        if let [x1, y1, x2, y2] = v[..] {
            use slint::platform::{PointerEventButton, WindowEvent};
            let win = ui.window();
            let at = |x: f32, y: f32| slint::LogicalPosition::new(x, y);
            slint::platform::update_timers_and_animations();
            window.draw_if_needed(|_| {});
            win.dispatch_event(WindowEvent::PointerMoved { position: at(x1, y1) });
            win.dispatch_event(WindowEvent::PointerPressed { position: at(x1, y1), button: PointerEventButton::Left });
            for k in 1..=10 {
                let t = k as f32 / 10.0;
                win.dispatch_event(WindowEvent::PointerMoved { position: at(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t) });
            }
        }
    }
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
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    let spots: Vec<slint::SharedString> = vrclc_core::overlay_protocol::ToastSpot::ALL.iter().map(|s| s.label().into()).collect();
    ui.set_toast_spot_names(slint::ModelRc::new(slint::VecModel::from(spots)));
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
        FriendRow { index: -1, ..friend("Sample User", "active", "Sample World · Friends+", "", true, 90) },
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
    ui.global::<MyStatus>().set_presets(ModelRc::new(VecModel::from(vec![SharedString::from("Ask Me · editing worlds"), SharedString::from("Join Me")])));
    ui.global::<MyStatus>().set_index(2);
    ui.global::<MyStatus>().set_text("editing worlds".into());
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

/// Made-up data for the rebuilt pages.
fn fill_pages(ui: &MainWindow) {
    use crate::{GameLine, GroupCard, LocationCard, Pages, PictureCard, TableCell, TableColumn, TableRow, TableView};
    let g = ui.global::<Pages>();
    let col = |t: &str, w: f32, s: bool, sort: bool| TableColumn { title: t.into(), width: w, stretch: s, sortable: sort, align_right: false };
    let c = |kind: i32, text: &str| TableCell { kind, text: text.into(), ..Default::default() };
    let status = |st: u32, text: &str| TableCell { kind: 3, text: text.into(), color: slint::Color::from_rgb_u8((st >> 16) as u8, (st >> 8) as u8, st as u8), ..Default::default() };
    let rank = |text: &str, col_: u32| TableCell { kind: 7, text: text.into(), color: slint::Color::from_rgb_u8((col_ >> 16) as u8, (col_ >> 8) as u8, col_ as u8), ..Default::default() };
    let face = |hue: u8| TableCell { kind: 4, has_image: hue > 0, image: if hue > 0 { round_sample(hue) } else { Default::default() }, ..Default::default() };
    let icon = |img: slint::Image| TableCell { kind: 5, icon: img, ..Default::default() };
    let rows = |v: Vec<Vec<TableCell>>| v;
    // Like the real tables: trailing button columns (no title, narrow) are pinned right.
    let view = |mut cols: Vec<TableColumn>, mut r: Vec<Vec<TableCell>>, pages: i32| {
        let split = cols.iter().rposition(|c| !(c.title.is_empty() && !c.stretch && c.width <= 60.0)).map_or(0, |i| i + 1);
        let pinned = cols.split_off(split);
        let rows: Vec<TableRow> = r
            .iter_mut()
            .map(|cells| {
                let pins = if cells.len() > split { cells.split_off(split) } else { Vec::new() };
                TableRow { cells: ModelRc::new(VecModel::from(cells.clone())), pinned: ModelRc::new(VecModel::from(pins)), ..Default::default() }
            })
            .collect();
        TableView {
        content_width: cols.iter().map(|c| c.width + 10.0).sum::<f32>() + 20.0,
        fixed_width: cols.iter().map(|c| if c.width <= 60.0 { c.width + 10.0 } else { 10.0 }).sum::<f32>() + 20.0,
        pinned_width: pinned.iter().map(|c| c.width + 10.0).sum::<f32>() + if pinned.is_empty() { 0.0 } else { 10.0 },
        pinned_columns: ModelRc::new(VecModel::from(pinned)),
        columns: ModelRc::new(VecModel::from(cols)),
        rows: ModelRc::new(VecModel::from(rows)),
        sort_column: 0,
        page: 1,
        pages,
        buttons: ModelRc::new(VecModel::from(if pages > 5 { vec![1, 2, 3, 0, pages] } else { (1..=pages).collect() })),
        per_page_index: 1,
        ..Default::default()
        }
    };
    g.set_feed(view(
        vec![col("Date", 120.0, false, true), col("Type", 90.0, false, true), col("User", 200.0, false, true), col("Detail", 200.0, true, false)],
        rows(vec![
            vec![c(0, "11/30 17:58"), c(2, "GPS"), c(6, "Example Friend"), c(0, "Sample World (Friends+)")],
            vec![c(0, "11/30 17:56"), c(2, "Online"), c(6, "Bluebird"), c(0, "In a private world")],
            vec![c(0, "11/30 17:56"), c(2, "Offline"), c(6, "Sleepy"), c(0, "")],
            vec![c(0, "11/30 17:51"), c(2, "Status"), c(6, "Busy Bee"), c(0, "Do Not Disturb · working")],
            vec![c(0, "11/30 17:44"), c(2, "Avatar"), c(6, "Green Thumb"), c(0, "Changed avatar")],
            vec![c(0, "11/30 17:43"), c(2, "Bio"), c(6, "Example Friend"), c(0, "Likes cozy worlds and long talks.")],
        ]),
        25,
    ));
    g.set_feed_types(ModelRc::new(VecModel::from(vec![false, true, true, false, false, false, false])));
    let loc = |name: &str, status: &str, note: &str, place: &str, hue: u8, bg: bool| LocationCard {
        name: name.into(),
        status: status.into(),
        note: note.into(),
        place: place.into(),
        icon: if hue > 0 { round_sample(hue) } else { Default::default() },
        has_icon: hue > 0,
        initial: name[..1].into(),
        background: if bg { sample_picture(260, 150, hue) } else { Default::default() },
        has_background: bg,
    };
    g.set_loc_cards(ModelRc::new(VecModel::from(vec![
        loc("Example Friend", "join me", "come hang out", "Sample World · Friends+", 140, true),
        loc("Bluebird", "active", "", "Private", 0, false),
        loc("Green Thumb", "active", "building", "Cozy Cabin · Public", 60, true),
        loc("Busy Bee", "busy", "working", "Private", 200, false),
        loc("Night Owl", "ask me", "Music is the answer", "Private", 30, false),
    ])));
    g.set_game_lines(ModelRc::new(VecModel::from(vec![
        GameLine { header: true, title: "Sample World · Friends+".into(), time: "11/29/2026, 11:11:08".into(), counts: "46 people · 27 friends · 1 videos".into(), ..Default::default() },
        GameLine { time: "11/29 12:17".into(), kind: "Player left".into(), kind_id: 1, name: "Sleepy".into(), ..Default::default() },
        GameLine { time: "11/29 12:15".into(), kind: "Player joined".into(), kind_id: 0, name: "Example Friend".into(), friend: true, ..Default::default() },
        GameLine { time: "11/29 12:12".into(), kind: "Video play".into(), kind_id: 2, name: "https://www.example.com/live/dj".into(), ..Default::default() },
        GameLine { header: true, collapsed: true, title: "Cozy Cabin · Public".into(), time: "11/28/2026, 21:02:11".into(), counts: "12 people · 3 friends · 0 videos".into(), ..Default::default() },
    ])));
    g.set_players_has(true);
    g.set_players_world("Sample World".into());
    g.set_players_author("Someone".into());
    g.set_players_picture(sample_picture(320, 200, 60));
    g.set_players_has_picture(true);
    g.set_players_instance("US · Friends+ · #12345".into());
    g.set_players_count("22 (1) — 1m".into());
    g.set_players_description("A made-up world for the screenshot with a long description that wraps onto a second line.".into());
    g.set_players(view(
        vec![col("Avatar", 40.0, false, false), col("Timer", 80.0, false, true), col("Display Name", 180.0, false, true), col("Rank", 110.0, false, true), col("Status", 180.0, true, false), col("Icons", 60.0, false, false), col("Platform", 70.0, false, true), col("Language", 100.0, false, true)],
        rows(vec![
            vec![face(90), c(0, "1m"), c(6, "Sample User"), rank("Trusted User", 0xa78bfa), status(0x22c55e, "TeamTux"), c(0, "18+"), c(0, "PC"), c(1, "ENG")],
            vec![face(140), c(0, "13m"), c(6, "Example Friend"), rank("Trusted User", 0xa78bfa), status(0x3b82f6, "Good vibez only"), c(0, "♥ 18+"), c(0, "PC"), c(1, "ENG JPN")],
            vec![face(0), c(0, "1m"), c(6, "Stranger"), rank("Known User", 0xf97316), status(0xf59e0b, "hmmm"), c(0, ""), c(0, "Android"), c(1, "SPA")],
        ]),
        1,
    ));
    let gc = |name: &str, count: &str, vis: &str, sel: bool, local: bool| GroupCard { name: name.into(), count: count.into(), visibility: vis.into(), selected: sel, local };
    g.set_fav_groups(ModelRc::new(VecModel::from(vec![gc("Worlds 1", "2/100", "Private", true, false), gc("Chill", "0/100", "Friends", false, false)])));
    g.set_fav_local_groups(ModelRc::new(VecModel::from(vec![gc("Later", "3", "On this computer", false, true)])));
    g.set_fav_title("Worlds 1 2/100".into());
    let pc = |t: &str, d: &str, hue: u8, round: bool, sel: bool| PictureCard {
        title: t.into(),
        detail: d.into(),
        picture: if round { round_sample(hue) } else { sample_picture(96, 72, hue) },
        has_picture: true,
        round,
        selected: sel,
        initial: t[..1].into(),
        ..Default::default()
    };
    g.set_fav_cards(ModelRc::new(VecModel::from(vec![pc("Example Cabin", "Someone (12)", 60, false, false), pc("Neon Plaza", "Builder (3)", 220, false, false)])));
    g.set_fav_move_targets(ModelRc::new(VecModel::from(vec![SharedString::from("Worlds 1"), SharedString::from("Chill"), SharedString::from("Local: Later")])));
    let icons = ui.global::<crate::Icons>();
    g.set_friendlist(view(
        vec![col("No.", 50.0, false, true), col("Avatar", 40.0, false, false), col("Display Name", 160.0, false, true), col("Rank", 110.0, false, true), col("Status", 200.0, false, true), col("Join Count", 85.0, false, true), col("Time Together", 110.0, false, true), col("Last Seen", 150.0, false, true), col("Mutual Friends", 110.0, false, true), col("Unfriend", 70.0, false, false)],
        rows(vec![
            vec![c(1, "302"), face(140), c(6, "Example Friend"), rank("Trusted User", 0xa78bfa), status(0x22c55e, "on Tau Ceti IV"), c(0, "32"), c(0, "21 hours"), c(0, "11/29/2026, 11:29:24"), c(0, "69"), icon(icons.get_user_minus())],
            vec![c(1, "301"), face(0), c(6, "Bluebird"), rank("Known User", 0xf97316), status(0xf59e0b, ""), c(0, "3"), c(0, "1 hour"), c(0, "04/19/2025, 22:17:56"), c(0, "19"), icon(icons.get_user_minus())],
        ]),
        15,
    ));
    g.set_notifications(view(
        vec![col("Date", 120.0, false, true), col("Type", 120.0, false, true), col("User", 160.0, false, true), col("Group", 140.0, false, true), col("Message", 240.0, true, true), col("", 36.0, false, false), col("", 50.0, false, false), col("", 36.0, false, false)],
        rows(vec![
            vec![c(0, "11/29 00:26"), c(2, "Invite"), c(6, "Example Friend"), c(0, ""), c(0, "Sample World · Friends+"), icon(icons.get_check()), icon(icons.get_close()), icon(icons.get_trash())],
            vec![c(0, "09/20 21:40"), c(2, "Group"), c(6, ""), c(0, "Example Club"), c(0, "Movie night this Friday at 8!"), c(0, ""), c(1, "Done"), icon(icons.get_trash())],
            vec![c(0, "09/19 18:02"), c(2, "Group"), c(6, ""), c(0, "Example Club"), c(0, "Weekly update! The club world moved to a new instance. The Friday movie night starts an hour later this week, and new members should read the rules channel before joining any events. Thanks everyone for a great month!"), c(0, ""), c(0, ""), icon(icons.get_trash())],
        ]),
        3,
    ));
    if let Some(t) = std::env::args().skip_while(|a| a != "--search-tab").nth(1).and_then(|t| t.parse().ok()) {
        g.set_search_tab(t);
        g.set_search_labs(true);
        // A short list, to check it starts at the top.
        let tiles: Vec<crate::Tile> = ["Example Club", "Sample Society"]
            .iter()
            .enumerate()
            .map(|(i, n)| crate::Tile { title: (*n).into(), detail: "EXMPL.1234 · 42 members".into(), round: true, initial: n[..1].into(), col: i as i32, row: 0, ..Default::default() })
            .collect();
        g.set_search_tiles(ModelRc::new(VecModel::from(tiles)));
        g.set_search_rows(1);
    }
    if std::env::args().any(|a| a == "--note") {
        g.set_note(crate::NoteView {
            kind: "Group announcement".into(),
            date: "09/19/2026, 18:02:11".into(),
            state: "Read".into(),
            group: "Example Club".into(),
            title: "Weekly update!".into(),
            message: "The club world moved to a new instance.\nThe Friday movie night starts an hour later this week, and new members should read the rules before joining any events.\n\nThanks everyone for a great month!".into(),
            picture: sample_picture(480, 270, 200),
            has_picture: true,
            read: true,
            decline_label: "".into(),
            ..Default::default()
        });
        g.set_note_open(true);
    }
    let av = |t: &str, hue: u8, current: bool, locked: bool| PictureCard { title: t.into(), picture: sample_picture(160, 100, hue), has_picture: true, pc: true, android: hue > 100, current, locked, ..Default::default() };
    g.set_avatar_cards(ModelRc::new(VecModel::from(vec![av("Retro Look", 200, true, true), av("BlockMan", 60, false, false), av("Cursed Cat", 30, false, false), av("Fox", 140, false, true)])));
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
