//! The parts of VRChat's API responses VRC-LC uses. Unknown fields are ignored and
//! missing ones get defaults, so additions on VRChat's side don't break anything.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TwoFactorMethod {
    /// A code from an authenticator app.
    Totp,
    /// A code VRChat emails to the user.
    EmailOtp,
    /// One of the account's one-time recovery codes.
    RecoveryCode,
}

impl TwoFactorMethod {
    pub(crate) fn from_api(s: &str) -> Option<Self> {
        match s {
            "totp" => Some(Self::Totp),
            "emailOtp" => Some(Self::EmailOtp),
            "otp" => Some(Self::RecoveryCode),
            _ => None,
        }
    }
}

/// The signed-in user (`GET /auth/user`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CurrentUser {
    pub id: String,
    pub display_name: String,
    pub status: String,
    pub status_description: String,
    pub bio: String,
    pub current_avatar_thumbnail_image_url: String,
    /// User IDs of every friend.
    pub friends: Vec<String>,
    pub online_friends: Vec<String>,
    pub active_friends: Vec<String>,
    pub offline_friends: Vec<String>,
}

/// Another user, as friend lists and profiles return them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LimitedUser {
    pub id: String,
    pub display_name: String,
    pub status: String,
    pub status_description: String,
    pub bio: String,
    /// `wrld_…:instance`, or a word such as `offline`, `private` or `traveling`.
    pub location: String,
    pub current_avatar_thumbnail_image_url: String,
    pub last_platform: String,
    /// Includes trust-rank tags such as `system_trust_known`.
    pub tags: Vec<String>,
    pub is_friend: bool,
}

impl LimitedUser {
    /// The trust rank shown on profiles, from the user's tags.
    pub fn trust_rank(&self) -> &'static str {
        let has = |t: &str| self.tags.iter().any(|x| x == t);
        if has("system_trust_veteran") {
            "Trusted User"
        } else if has("system_trust_trusted") {
            "Known User"
        } else if has("system_trust_known") {
            "User"
        } else if has("system_trust_basic") {
            "New User"
        } else {
            "Visitor"
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct World {
    pub id: String,
    pub name: String,
    pub author_id: String,
    pub author_name: String,
    pub description: String,
    pub capacity: u32,
    pub image_url: String,
    pub thumbnail_image_url: String,
    pub occupants: u32,
    pub visits: u64,
    pub favorites: u64,
    pub tags: Vec<String>,
}
