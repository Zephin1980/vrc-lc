//! A small client for the VRChat web API.
//!
//! Endpoints and shapes follow the community-maintained API documentation
//! (vrchatapi.github.io); VRChat publishes no official docs. The client is deliberately
//! polite: it identifies itself with its own User-Agent, spaces requests out, backs off
//! when told to, and only does what a person clicking around the website would do.

mod details;
mod favorites;
mod group_admin;
mod groups;
mod models;
mod social;

pub use details::{PublicProfile, ProfileGroupRef, WorldFavoriteList, PlayerModeration, FavoriteLimits, FavoriteLimitsPerGroup, GroupAnnouncement, GroupRole, MutualFriend, RepresentedGroup, UserGroup, file_ref};
pub use favorites::{Avatar, FavoriteGroup, FavoriteKind, Favorite, FavoritedThing};
pub use group_admin::{GROUP_PERMISSIONS, GroupEvent, EVENT_CATEGORIES, has_permission};
pub use groups::{Group, GroupMember, GroupPost, MyGroup, user_ids_in};
pub use models::{Badge, CurrentUser, LimitedUser, TwoFactorMethod, UnityPackage, World, author_tags, platform_list};
pub use social::{InstanceInfo, LabsFilter, LimitedWorld, MessageKind, NewInstanceAccess, REGIONS, SavedMessage, Status};

use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::cookie::{CookieStore, Jar};
use reqwest::{Method, RequestBuilder, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::Instant;

pub const DEFAULT_BASE_URL: &str = "https://api.vrchat.cloud/api/1/";

/// Who we are, sent with every request. VRChat asks third-party tools for a
/// distinctive User-Agent so it can tell them apart from browsers.
pub fn default_user_agent() -> String {
    format!("VRC-LC/{} (VR Chat Linux Companion)", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub base_url: String,
    pub user_agent: String,
    /// Smallest gap between two requests.
    pub min_interval: Duration,
    /// How many times to retry after "too many requests" before giving up.
    pub max_retries: u32,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            user_agent: default_user_agent(),
            min_interval: Duration::from_millis(500),
            max_retries: 3,
        }
    }
}

/// The cookies that keep a login alive, so the user doesn't sign in on every start.
/// Treat as a password: store it in the system keyring, never in plain settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTokens {
    pub auth: Option<String>,
    pub two_factor_auth: Option<String>,
}

#[derive(Debug)]
pub enum ApiError {
    /// Wrong username or password, or the saved session has expired.
    Unauthorized(String),
    /// VRChat asked us to slow down and we gave up after retrying.
    RateLimited,
    /// Any other error response.
    Http { status: u16, message: String },
    /// No connection, DNS failure, timeout, TLS problem.
    Network(reqwest::Error),
    /// The response wasn't what the API normally returns.
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized(m) => write!(f, "not signed in: {m}"),
            ApiError::RateLimited => f.write_str("VRChat is limiting requests; try again in a minute"),
            ApiError::Http { status, message } => write!(f, "VRChat returned {status}: {message}"),
            ApiError::Network(e) => write!(f, "can't reach VRChat: {e}"),
            ApiError::Decode(m) => write!(f, "unexpected response from VRChat: {m}"),
        }
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;

/// What signing in led to.
#[derive(Debug, Clone, PartialEq)]
pub enum Login {
    SignedIn(Box<CurrentUser>),
    /// The password was right; now one of these second factors is needed.
    NeedsTwoFactor(Vec<TwoFactorMethod>),
}

/// The characters `encodeURIComponent` leaves alone. VRChat expects the username and
/// password URL-encoded this way before they go into the Basic auth header.
const URI_COMPONENT: &AsciiSet =
    &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');

/// For instance locations in a path (`wrld_…:12345~region(eu)`): VRChat expects the `:`
/// between world and instance as is, and rejects it percent-encoded ("malformed url").
const LOCATION: &AsciiSet = &URI_COMPONENT.remove(b':');

pub struct ApiClient {
    http: reqwest::Client,
    jar: Arc<Jar>,
    base: Url,
    config: ApiConfig,
    next_request_at: Mutex<Instant>,
    /// Whether VRChat's servers answered the last request, and what went wrong if not.
    reachable: std::sync::Mutex<Option<(bool, String)>>,
}

impl ApiClient {
    pub fn new(config: ApiConfig) -> ApiResult<Self> {
        let mut base = Url::parse(&config.base_url).map_err(|e| ApiError::Decode(format!("bad base URL: {e}")))?;
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let jar = Arc::new(Jar::default());
        let http = reqwest::Client::builder()
            .user_agent(config.user_agent.clone())
            .cookie_provider(jar.clone())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(ApiError::Network)?;
        Ok(Self { http, jar, base, config, next_request_at: Mutex::new(Instant::now()), reachable: std::sync::Mutex::new(None) })
    }

    /// A picture downloader that shares this client's sign-in.
    pub fn picture_fetcher(&self, cache_dir: Option<std::path::PathBuf>) -> crate::images::PictureFetcher {
        crate::images::PictureFetcher { http: self.http.clone(), api_host: self.base.host_str().unwrap_or_default().to_string(), cache_dir }
    }

    /// `Some(true)` when VRChat answered the last request (even with an error such as 404),
    /// `Some(false)` with the reason when it couldn't be reached or failed on its side,
    /// `None` before the first request.
    pub fn reachability(&self) -> Option<(bool, String)> {
        self.reachable.lock().unwrap().clone()
    }

    fn set_reachable(&self, ok: bool, detail: String) {
        *self.reachable.lock().unwrap() = Some((ok, detail));
    }

    /// Restores a saved login.
    pub fn restore_session(&self, tokens: &SessionTokens) {
        if let Some(auth) = &tokens.auth {
            self.jar.add_cookie_str(&format!("auth={auth}; Path=/"), &self.base);
        }
        if let Some(tfa) = &tokens.two_factor_auth {
            self.jar.add_cookie_str(&format!("twoFactorAuth={tfa}; Path=/"), &self.base);
        }
    }

    /// The current login cookies, to save for next time.
    pub fn session_tokens(&self) -> SessionTokens {
        let mut tokens = SessionTokens::default();
        let Some(header) = self.jar.cookies(&self.base) else { return tokens };
        for pair in header.to_str().unwrap_or("").split(';') {
            match pair.trim().split_once('=') {
                Some(("auth", v)) => tokens.auth = Some(v.to_string()),
                Some(("twoFactorAuth", v)) => tokens.two_factor_auth = Some(v.to_string()),
                _ => {}
            }
        }
        tokens
    }

    /// Signs in with a username (or email) and password.
    pub async fn login(&self, username: &str, password: &str) -> ApiResult<Login> {
        let user = utf8_percent_encode(username, URI_COMPONENT).to_string();
        let pass = utf8_percent_encode(password, URI_COMPONENT).to_string();
        let resp = self.send(|| self.request(Method::GET, "auth/user").basic_auth(&user, Some(&pass))).await?;
        parse_login(resp).await
    }

    /// Checks the saved session. `Unauthorized` means the user needs to sign in again.
    pub async fn current_user(&self) -> ApiResult<Login> {
        let resp = self.send(|| self.request(Method::GET, "auth/user")).await?;
        parse_login(resp).await
    }

    /// Sends a second-factor code. Returns false if the code was wrong.
    pub async fn verify_two_factor(&self, method: TwoFactorMethod, code: &str) -> ApiResult<bool> {
        let path = match method {
            TwoFactorMethod::Totp => "auth/twofactorauth/totp/verify",
            TwoFactorMethod::EmailOtp => "auth/twofactorauth/emailotp/verify",
            TwoFactorMethod::RecoveryCode => "auth/twofactorauth/otp/verify",
        };
        let body = serde_json::json!({ "code": code.trim() });
        let resp = self.send(|| self.request(Method::POST, path).json(&body)).await;
        match resp {
            Ok(resp) => {
                #[derive(Deserialize)]
                struct Verified {
                    #[serde(default)]
                    verified: bool,
                }
                Ok(decode::<Verified>(resp).await?.verified)
            }
            // A wrong code comes back as 400 or 401 depending on the method.
            Err(ApiError::Http { status: 400, .. }) | Err(ApiError::Unauthorized(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn logout(&self) -> ApiResult<()> {
        self.send(|| self.request(Method::PUT, "logout")).await?;
        Ok(())
    }

    /// The signed-in user's friends. `offline: false` lists those online or active on the
    /// website; `true` lists the rest. Pages through the whole list.
    pub async fn friends(&self, offline: bool) -> ApiResult<Vec<LimitedUser>> {
        const PAGE: usize = 100;
        let mut all = Vec::new();
        loop {
            let query = [("offline", offline.to_string()), ("n", PAGE.to_string()), ("offset", all.len().to_string())];
            let resp = self.send(|| self.request(Method::GET, "auth/user/friends").query(&query)).await?;
            let page: Vec<LimitedUser> = decode(resp).await?;
            let done = page.len() < PAGE;
            all.extend(page);
            if done {
                return Ok(all);
            }
        }
    }

    pub async fn user(&self, user_id: &str) -> ApiResult<LimitedUser> {
        let path = format!("users/{}", utf8_percent_encode(user_id, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    pub async fn world(&self, world_id: &str) -> ApiResult<World> {
        let path = format!("worlds/{}", utf8_percent_encode(world_id, URI_COMPONENT));
        decode(self.send(|| self.request(Method::GET, &path)).await?).await
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = self.base.join(path).expect("API paths are relative and valid");
        self.http.request(method, url)
    }

    /// Sends a request built by `build`, spacing requests out and retrying on 429.
    async fn send(&self, build: impl Fn() -> RequestBuilder) -> ApiResult<reqwest::Response> {
        let mut attempt = 0;
        loop {
            let queued = Instant::now();
            self.wait_turn().await;
            let sent = Instant::now();
            let request = build().build().map_err(ApiError::Network)?;
            let what = format!("{} /{}", request.method(), request.url().path().trim_start_matches(self.base.path()));
            let result = self.http.execute(request).await;
            // Note slow requests, split into time spent waiting our turn and VRChat's answer.
            let (waited, answered) = (sent - queued, sent.elapsed());
            // (A click shows the wait from 0.3 s, so short delays can be traced too.)
            if waited > Duration::from_millis(300) || waited + answered > Duration::from_secs(2) {
                crate::applog::info(&format!("slow: {what} waited {:.1}s for its turn, VRChat answered in {:.1}s", waited.as_secs_f32(), answered.as_secs_f32()));
            }
            let resp = match result {
                Ok(r) => r,
                Err(e) => {
                    crate::applog::warn(&format!("{what}: no response: {e}"));
                    self.set_reachable(false, format!("no response: {e}"));
                    return Err(ApiError::Network(e));
                }
            };
            let status = resp.status();
            if status.is_server_error() {
                self.set_reachable(false, format!("VRChat answered {}", status.as_u16()));
            } else {
                self.set_reachable(true, String::new());
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                crate::applog::warn(&format!("{what}: 429, slowing down"));
                if attempt >= self.config.max_retries {
                    return Err(ApiError::RateLimited);
                }
                let wait = retry_after(&resp).unwrap_or(Duration::from_secs(5 << attempt)).min(Duration::from_secs(120));
                *self.next_request_at.lock().await = Instant::now() + wait;
                attempt += 1;
                continue;
            }
            if status.is_success() {
                return Ok(resp);
            }
            let message = error_message(resp).await;
            crate::applog::warn(&format!("{what}: {} {message}", status.as_u16()));
            return Err(if status == StatusCode::UNAUTHORIZED {
                ApiError::Unauthorized(message)
            } else {
                ApiError::Http { status: status.as_u16(), message }
            });
        }
    }

    /// Keeps requests to one per `min_interval` on average, but lets a page's worth go
    /// together after a quiet spell (opening a group makes eight at once).
    ///
    /// Two lanes share that one pace (VRChat limits the account, not the lane). Requests
    /// made under `ApiClient::first` (what you clicked) book the next free turn. Others
    /// (sign-in, re-syncs, look-ups behind the scenes) only take a turn that's free now,
    /// and check again when it comes; so a click waits at most a turn or so, not behind
    /// every background request booked before it (it used to wait seconds after start).
    async fn wait_turn(&self) {
        const BURST: u32 = 8;
        let first = FIRST.try_with(|f| *f).unwrap_or(false);
        loop {
            let mut next = self.next_request_at.lock().await;
            let now = Instant::now();
            let floor = now.checked_sub(self.config.min_interval * (BURST - 1)).unwrap_or(now);
            let start = (*next).max(floor);
            if first || start <= now {
                *next = start + self.config.min_interval;
                drop(next);
                if start > now {
                    tokio::time::sleep_until(start).await;
                }
                return;
            }
            drop(next);
            tokio::time::sleep_until(start).await;
        }
    }

    /// Runs `work` with its requests in the first lane (see `wait_turn`).
    pub async fn first<T>(work: impl std::future::Future<Output = T>) -> T {
        FIRST.scope(true, work).await
    }
}

tokio::task_local! {
    /// Set for requests made for what you clicked (see `ApiClient::wait_turn`).
    static FIRST: bool;
}

fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let secs: u64 = resp.headers().get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse().ok()?;
    Some(Duration::from_secs(secs))
}

/// Pulls `error.message` out of an error body, falling back to the status text.
async fn error_message(resp: reqwest::Response) -> String {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string())
}

async fn decode<T: DeserializeOwned>(resp: reqwest::Response) -> ApiResult<T> {
    let body = resp.bytes().await.map_err(ApiError::Network)?;
    serde_json::from_slice(&body).map_err(|e| ApiError::Decode(e.to_string()))
}

async fn parse_login(resp: reqwest::Response) -> ApiResult<Login> {
    let value: serde_json::Value = decode(resp).await?;
    if let Some(methods) = value.get("requiresTwoFactorAuth").and_then(|m| m.as_array()) {
        let methods = methods.iter().filter_map(|m| m.as_str()).filter_map(TwoFactorMethod::from_api).collect();
        return Ok(Login::NeedsTwoFactor(methods));
    }
    let user: CurrentUser = serde_json::from_value(value).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(Login::SignedIn(Box::new(user)))
}

#[cfg(test)]
mod tests;
