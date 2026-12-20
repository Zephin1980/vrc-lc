//! Tests against a local fake server. Nothing here talks to VRChat.

use super::*;
use serde_json::json;
use wiremock::matchers::{body_json, header, header_exists, header_regex, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn client(server: &MockServer) -> ApiClient {
    ApiClient::new(ApiConfig {
        base_url: format!("{}/api/1", server.uri()),
        min_interval: Duration::ZERO,
        ..ApiConfig::default()
    })
    .unwrap()
}

#[tokio::test]
async fn login_with_two_factor_and_saved_session() {
    let server = MockServer::start().await;
    // "Some User:p@ss word" URL-encoded, then base64: U29tZSUyMFVzZXI6cCU0MHNzJTIwd29yZA==
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .and(header("authorization", "Basic U29tZSUyMFVzZXI6cCU0MHNzJTIwd29yZA=="))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "auth=authcookie_123; Path=/; HttpOnly")
                .set_body_json(json!({ "requiresTwoFactorAuth": ["totp", "otp", "somethingNew"] })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/1/auth/twofactorauth/totp/verify"))
        .and(body_json(json!({ "code": "123456" })))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "twoFactorAuth=tfa_456; Path=/; HttpOnly")
                .set_body_json(json!({ "verified": true })),
        )
        .mount(&server)
        .await;

    let api = client(&server).await;
    let login = api.login("Some User", "p@ss word").await.unwrap();
    assert_eq!(login, Login::NeedsTwoFactor(vec![TwoFactorMethod::Totp, TwoFactorMethod::RecoveryCode]));
    assert!(api.verify_two_factor(TwoFactorMethod::Totp, " 123456 ").await.unwrap());

    let tokens = api.session_tokens();
    assert_eq!(tokens.auth.as_deref(), Some("authcookie_123"));
    assert_eq!(tokens.two_factor_auth.as_deref(), Some("tfa_456"));

    // A fresh client with the saved cookies is signed in without a password.
    let restored_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        // Cookie order isn't guaranteed, so check each one.
        .and(header_regex("cookie", r"(^|; )auth=authcookie_123(;|$)"))
        .and(header_regex("cookie", r"(^|; )twoFactorAuth=tfa_456(;|$)"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "usr_me", "displayName": "Me", "status": "active", "friends": ["usr_a", "usr_b"], "someNewField": 1
        })))
        .mount(&restored_server)
        .await;
    let restored = client(&restored_server).await;
    restored.restore_session(&tokens);
    let Login::SignedIn(me) = restored.current_user().await.unwrap() else { panic!("expected a signed-in user") };
    assert_eq!(me.display_name, "Me");
    assert_eq!(me.friends.len(), 2);
}

#[tokio::test]
async fn wrong_password_and_wrong_code() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": "Invalid Username/Email or Password", "status_code": 401 }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/1/auth/twofactorauth/emailotp/verify"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "error": { "message": "bad code" } })))
        .mount(&server)
        .await;

    let api = client(&server).await;
    match api.login("me", "wrong").await {
        Err(ApiError::Unauthorized(m)) => assert_eq!(m, "Invalid Username/Email or Password"),
        other => panic!("expected Unauthorized, got {other:?}"),
    }
    assert!(!api.verify_two_factor(TwoFactorMethod::EmailOtp, "000000").await.unwrap());
}

#[tokio::test]
async fn friends_are_paged_and_trust_ranks_read() {
    let server = MockServer::start().await;
    let page = |start: usize, n: usize| {
        (start..start + n)
            .map(|i| json!({ "id": format!("usr_{i}"), "displayName": format!("Friend {i}"), "location": "offline", "tags": ["system_trust_known"] }))
            .collect::<Vec<_>>()
    };
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .and(query_param("offline", "true"))
        .and(query_param("offset", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(0, 100)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/auth/user/friends"))
        .and(query_param("offset", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(100, 7)))
        .mount(&server)
        .await;

    let friends = client(&server).await.friends(true).await.unwrap();
    assert_eq!(friends.len(), 107);
    assert_eq!(friends[106].display_name, "Friend 106");
    assert_eq!(friends[0].trust_rank(), "User");
}

#[tokio::test]
async fn backs_off_on_429_then_gives_up() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/worlds/wrld_x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/worlds/wrld_x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "wrld_x", "name": "Test World", "capacity": 32 })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/1/worlds/wrld_busy"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .expect(4) // the first try plus three retries
        .mount(&server)
        .await;

    let api = client(&server).await;
    let world = api.world("wrld_x").await.unwrap();
    assert_eq!((world.name.as_str(), world.capacity), ("Test World", 32));
    assert!(matches!(api.world("wrld_busy").await, Err(ApiError::RateLimited)));
}

#[tokio::test]
async fn sends_our_user_agent_and_spaces_requests() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/1/users/usr_x"))
        .and(header("user-agent", default_user_agent().as_str()))
        .and(header_exists("user-agent"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "usr_x", "displayName": "X" })))
        .mount(&server)
        .await;
    let api = ApiClient::new(ApiConfig {
        base_url: format!("{}/api/1/", server.uri()),
        min_interval: Duration::from_millis(150),
        ..ApiConfig::default()
    })
    .unwrap();
    let start = std::time::Instant::now();
    for _ in 0..3 {
        assert_eq!(api.user("usr_x").await.unwrap().display_name, "X");
    }
    assert!(start.elapsed() >= Duration::from_millis(300), "three requests need two gaps");
}

#[tokio::test]
async fn clicks_go_ahead_of_background_requests() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "wrld_x", "name": "X" })))
        .mount(&server)
        .await;
    let api = std::sync::Arc::new(
        ApiClient::new(ApiConfig { base_url: format!("{}/api/1", server.uri()), min_interval: Duration::from_millis(100), ..ApiConfig::default() }).unwrap(),
    );
    // Twenty background look-ups: the burst of 8, then the rest at the pace (~1.2 s more).
    let started = Instant::now();
    let mut background = tokio::task::JoinSet::new();
    for i in 0..20 {
        let api = api.clone();
        background.spawn(async move { api.world(&format!("wrld_{i}")).await.map(|_| Instant::now()) });
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    // A click while they wait: it takes the next turn, not the 21st.
    ApiClient::first(api.world("wrld_click")).await.unwrap();
    let click = started.elapsed();
    let mut last = started;
    while let Some(done) = background.join_next().await {
        last = last.max(done.unwrap().unwrap());
    }
    assert!(click < Duration::from_millis(400), "the click waited {click:?}");
    assert!(last - started > Duration::from_millis(1000), "background requests weren't paced");
}
