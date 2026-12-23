use super::*;
use crate::api::SessionTokens;
use futures_util::SinkExt;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn restores_session_loads_friends_and_follows_pipeline() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .and(query_param("offline", "false"))
        // Loaded once at sign-in; the first pipeline connection doesn't reload it.
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": "usr_a", "displayName": "Ann", "location": "wrld_1:5~region(eu)" }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .and(query_param("offline", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": "usr_b", "displayName": "Bo", "location": "offline" }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/worlds/wrld_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "wrld_1", "name": "Cozy Cabin" })))
        .expect(1..=2) // looked up, then cached (a live update may ask once more while the background lookup is out)
        .mount(&server)
        .await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let online = r#"{"type":"friend-online","content":"{\"userId\":\"usr_b\",\"location\":\"wrld_1:9\"}"}"#;
        ws.send(Message::Text(online.into())).await.unwrap();
        while ws.next().await.is_some() {}
    });

    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
        history_path: None,
        picture_cache: None,
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let sink = updates.clone();
    let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));

    // Wait until Bo shows up as online through the pipeline.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = updates.lock().unwrap().iter().any(|u| matches!(u, Update::FriendChange { change: FriendChange::CameOnline { name, .. }, .. } if name == "Bo"));
        if done {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no pipeline update: {:#?}", updates.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(cmd_tx);
    task.await.unwrap();

    let updates = updates.lock().unwrap();
    assert!(updates.iter().any(|u| matches!(u, Update::SignedIn { user, .. } if user.display_name == "Me")));
    let Some(Update::Friends(last)) = updates.iter().rev().find(|u| matches!(u, Update::Friends(_))) else { panic!("no friends update") };
    let names: Vec<_> = last.iter().map(|v| (v.friend.user.display_name.as_str(), v.world_name.as_deref())).collect();
    assert_eq!(names, [("Ann", Some("Cozy Cabin")), ("Bo", Some("Cozy Cabin"))]);
}

#[tokio::test]
async fn long_jobs_run_in_the_background() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    // Three slow mutual-friend lookups, then a quick avatar.
    for id in ["usr_1", "usr_2", "usr_3"] {
        Mock::given(method("GET"))
            .and(path(format!("/api/1/users/{id}/mutuals/friends")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "usr_x", "displayName": "X" }])).set_delay(Duration::from_millis(300)))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/1/avatars/avtr_quick"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "avtr_quick", "name": "Quick" })))
        .mount(&server)
        .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        while ws.next().await.is_some() {}
    });
    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
        history_path: None,
        picture_cache: None,
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let sink = updates.clone();
    let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));
    let ids: Vec<String> = ["usr_1", "usr_2", "usr_3"].iter().map(|s| s.to_string()).collect();
    cmd_tx.send(Command::LoadMutualCounts { user_ids: ids.clone() }).await.unwrap();
    // Asking again while it runs doesn't start a second job.
    cmd_tx.send(Command::LoadMutualCounts { user_ids: ids }).await.unwrap();
    cmd_tx.send(Command::LoadAvatar { avatar_id: "avtr_quick".into() }).await.unwrap();
    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(5);
    let mut avatar_at = None;
    loop {
        let (avatar, counts) = {
            let u = updates.lock().unwrap();
            (u.iter().any(|u| matches!(u, Update::AvatarInfo(a) if a.id == "avtr_quick")), u.iter().filter(|u| matches!(u, Update::MutualCount { count: 1, .. })).count())
        };
        if avatar && avatar_at.is_none() {
            avatar_at = Some(started.elapsed());
        }
        if avatar && counts == 3 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "jobs didn't finish: {:#?}", updates.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(avatar_at.unwrap() < Duration::from_millis(250), "the avatar waited for the mutual friends: {avatar_at:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let u = updates.lock().unwrap();
    assert_eq!(u.iter().filter(|u| matches!(u, Update::MutualCount { .. })).count(), 3, "only one job ran");
    assert!(u.iter().any(|u| matches!(u, Update::Done(m) if m.contains("Already loading"))));
    drop(u);
    drop(cmd_tx);
    task.await.unwrap();
}

#[tokio::test]
async fn loads_run_side_by_side() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    // A slow world, then a quick avatar asked for right after it.
    Mock::given(method("GET"))
        .and(path("/api/1/worlds/wrld_slow"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "wrld_slow", "name": "Slow World" })).set_delay(Duration::from_millis(800)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/avatars/avtr_quick"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "avtr_quick", "name": "Quick" })).set_delay(Duration::from_millis(100)))
        // Asked for twice while the first is out: VRChat only hears it once.
        .expect(1)
        .mount(&server)
        .await;
    // A profile that's gone: its failure is still reported.
    Mock::given(method("GET"))
        .and(path("/api/1/users/usr_gone"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "error": { "message": "User not found" } })))
        .mount(&server)
        .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        while ws.next().await.is_some() {}
    });
    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
        history_path: None,
        picture_cache: None,
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let sink = updates.clone();
    let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));
    cmd_tx.send(Command::LoadWorld { world_id: "wrld_slow".into() }).await.unwrap();
    cmd_tx.send(Command::LoadAvatar { avatar_id: "avtr_quick".into() }).await.unwrap();
    cmd_tx.send(Command::LoadAvatar { avatar_id: "avtr_quick".into() }).await.unwrap();
    cmd_tx.send(Command::LoadUser { user_id: "usr_gone".into() }).await.unwrap();
    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(5);
    let (mut avatar_at, mut world_at) = (None, None);
    while avatar_at.is_none() || world_at.is_none() {
        {
            let u = updates.lock().unwrap();
            if avatar_at.is_none() && u.iter().any(|u| matches!(u, Update::AvatarInfo(a) if a.id == "avtr_quick")) {
                avatar_at = Some(started.elapsed());
            }
            if world_at.is_none() && u.iter().any(|u| matches!(u, Update::WorldInfo(w) if w.id == "wrld_slow")) {
                world_at = Some(started.elapsed());
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "loads didn't finish: {:#?}", updates.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(avatar_at.unwrap() < Duration::from_millis(500), "the avatar waited for the world: {avatar_at:?}");
    assert!(world_at.unwrap() >= Duration::from_millis(800));
    drop(cmd_tx);
    task.await.unwrap();
    assert!(updates.lock().unwrap().iter().any(|u| matches!(u, Update::Problem(p) if p.starts_with("Couldn't load that profile"))));
}

#[tokio::test]
async fn failed_friends_load_is_retried_soon() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })))
        .mount(&server)
        .await;
    // VRChat has a hiccup on the first load, then answers.
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .and(query_param("offline", "false"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "usr_a", "displayName": "Ann", "location": "offline" }])))
        .mount(&server)
        .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        while ws.next().await.is_some() {}
    });
    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig { url: format!("ws://{ws_addr}/"), ..PipelineConfig::default() },
        history_path: None,
        picture_cache: None,
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let sink = updates.clone();
    let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = updates.lock().unwrap().iter().any(|u| matches!(u, Update::Friends(list) if list.len() == 1));
        if done {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "friends never loaded: {:#?}", updates.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(cmd_tx);
    task.await.unwrap();
    assert!(updates.lock().unwrap().iter().any(|u| matches!(u, Update::Problem(p) if p.contains("Couldn't load friends"))));
}

#[tokio::test]
async fn expired_saved_session_asks_to_sign_in_and_forgets_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "error": { "message": "Missing Credentials" } })))
        .mount(&server)
        .await;
    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("old".into()), two_factor_auth: None }).await.unwrap();
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    drop(cmd_tx); // run restores, then stops because there are no commands
    let sink = updates.clone();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig::default(),
        history_path: None,
        picture_cache: None,
    };
    run(config, store.clone(), cmd_rx, move |u| sink.lock().unwrap().push(u)).await;
    assert!(matches!(updates.lock().unwrap().last(), Some(Update::SignedOut { message: Some(m) }) if m.contains("expired")));
    assert_eq!(store.load().await.unwrap(), None);
}

use futures_util::StreamExt;

#[tokio::test]
async fn pictures_arrive_while_sign_in_is_still_busy() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        // A slow sign-in: the account loop is busy with it for 2 s.
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_me", "displayName": "Me" })).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    Mock::given(method("GET"))
        .and(path("/api/1/image/file_pic/1/256"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png))
        .mount(&server)
        .await;

    let store = SecretStore::memory();
    store.save(&SessionTokens { auth: Some("tok".into()), two_factor_auth: None }).await.unwrap();
    let config = AccountConfig {
        api: ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() },
        pipeline: PipelineConfig::default(),
        history_path: None,
        picture_cache: None,
    };
    let updates = Arc::new(Mutex::new(Vec::new()));
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let sink = updates.clone();
    let task = tokio::spawn(run(config, store, cmd_rx, move |u| sink.lock().unwrap().push(u)));
    let url = format!("{}/api/1/image/file_pic/1/256", server.uri());
    cmd_tx.send(Command::LoadPictures { requests: vec![crate::images::PictureRequest { url: url.clone(), size: 4 }], urgent: false }).await.unwrap();

    let started = tokio::time::Instant::now();
    loop {
        let got = updates.lock().unwrap().iter().any(|u| matches!(u, Update::Picture(p) if p.request.url == url && p.picture.is_some()));
        if got {
            break;
        }
        assert!(started.elapsed() < Duration::from_millis(1500), "the picture waited for sign-in: {:#?}", updates.lock().unwrap());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!updates.lock().unwrap().iter().any(|u| matches!(u, Update::SignedIn { .. })), "sign-in was meant to be still under way");
    drop(cmd_tx);
    let _ = tokio::time::timeout(Duration::from_secs(10), task).await;
}

#[tokio::test]
async fn your_own_profile_lists_your_private_avatars_and_worlds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/avatars"))
        .and(query_param("user", "me"))
        .and(query_param("releaseStatus", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "avtr_secret", "name": "Secret Me", "releaseStatus": "private" }])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/avatars"))
        .and(query_param("userId", "usr_other"))
        .and(query_param("releaseStatus", "public"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "avtr_pub", "name": "Public One", "releaseStatus": "public" }])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/worlds"))
        .and(query_param("user", "me"))
        .and(query_param("releaseStatus", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": "wrld_wip", "name": "Work in Progress", "releaseStatus": "private" }])))
        .mount(&server)
        .await;
    let api = crate::api::ApiClient::new(ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::ZERO, ..ApiConfig::default() }).unwrap();

    let mine = loads::user_tab(&api, "usr_me", UserTab::Avatars, true).await.unwrap();
    assert_eq!((mine[0].name.as_str(), mine[0].detail.as_str()), ("Secret Me", "private"));
    let theirs = loads::user_tab(&api, "usr_other", UserTab::Avatars, false).await.unwrap();
    assert_eq!(theirs[0].name, "Public One");
    let worlds = loads::user_tab(&api, "usr_me", UserTab::Worlds, true).await.unwrap();
    assert_eq!((worlds[0].name.as_str(), worlds[0].detail.as_str()), ("Work in Progress", "Private"));
}
