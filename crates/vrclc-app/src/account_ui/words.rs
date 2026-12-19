//! Turning VRChat's values into words: dates, durations, places, platforms, languages.

use super::*;

pub(crate) fn performance_words(rating: &str) -> &str {
    match rating {
        "VeryPoor" => "Very Poor",
        other => other,
    }
}

/// "Mar 4, 2021" from an ISO 8601 time; `None` for empty or "none".
pub(crate) fn short_date(iso: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.with_timezone(&Local).format("%b %-d, %Y").to_string())
}

/// 48210 as "48,210".
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "45 min", "3 h 20 min", "26 h".
pub(crate) fn duration_words(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{m} min"),
        m if m < 24 * 60 && m % 60 != 0 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{} h", m / 60),
    }
}

/// The platform someone last played on, in words.
pub(crate) fn platform_words(platform: &str) -> Option<&'static str> {
    match platform {
        "standalonewindows" => Some("PC"),
        "android" => Some("Android or Quest"),
        "ios" => Some("iPhone or iPad"),
        _ => None,
    }
}

/// VRChat's three-letter language tags in words.
pub(crate) fn language_name(code: &str) -> &str {
    match code {
        "eng" => "English",
        "jpn" => "Japanese",
        "kor" => "Korean",
        "zho" => "Chinese",
        "deu" => "German",
        "fra" => "French",
        "spa" => "Spanish",
        "por" => "Portuguese",
        "ita" => "Italian",
        "nld" => "Dutch",
        "rus" => "Russian",
        "ukr" => "Ukrainian",
        "pol" => "Polish",
        "swe" => "Swedish",
        "nor" => "Norwegian",
        "dan" => "Danish",
        "fin" => "Finnish",
        "tur" => "Turkish",
        "ara" => "Arabic",
        "heb" => "Hebrew",
        "tha" => "Thai",
        "vie" => "Vietnamese",
        "ind" => "Indonesian",
        "msa" => "Malay",
        "fil" | "tgl" => "Filipino",
        "hin" => "Hindi",
        "ase" => "American Sign Language",
        "bfi" => "British Sign Language",
        "dse" => "Dutch Sign Language",
        "fsl" => "French Sign Language",
        "jsl" => "Japanese Sign Language",
        "kvk" => "Korean Sign Language",
        other => other,
    }
}

/// A friend's place for the list and profile: the world name when known.
pub(crate) fn place_text(location: &str, world_name: Option<&str>) -> String {
    match (world_name, location) {
        (_, "private") => "In a private world".into(),
        (_, "traveling") => "Traveling".into(),
        (Some(world), loc) => match Location::parse(loc) {
            Some(l) => format!("{world} ({})", l.access),
            None => world.to_string(),
        },
        (None, loc) => match Location::parse(loc) {
            Some(l) => format!("In {} instance", with_article(&l.access.to_string())),
            None => "In game".into(),
        },
    }
}

/// "21:05" for today, "Nov 3 21:05" for earlier days.
pub(super) fn day_time(t: NaiveDateTime) -> String {
    if t.date() == Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%b %-d %H:%M").to_string()
    }
}

pub(super) fn describe_change(change: &FriendChange) -> String {
    match change {
        FriendChange::CameOnline { name, location, .. } => format!("{name} came online ({})", place_word(location)),
        FriendChange::WentOffline { name, .. } => format!("{name} went offline"),
        FriendChange::Moved { name, location, .. } => format!("{name} is now {}", place_word(location)),
        FriendChange::StatusChanged { name, status, description, .. } => {
            let label = Status::from_api(status).map(Status::label).unwrap_or(status.as_str());
            if description.is_empty() { format!("{name} is now {label}") } else { format!("{name} is now {label}: {description}") }
        }
        FriendChange::Added { name, .. } => format!("{name} is now your friend"),
        FriendChange::Removed { name, .. } => format!("{name} is no longer your friend"),
        FriendChange::AvatarChanged { name, .. } => format!("{name} changed avatar"),
        FriendChange::BioChanged { name, .. } => format!("{name} updated their bio"),
    }
}

pub(super) fn with_article(word: &str) -> String {
    let article = if word.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
    format!("{article} {word}")
}

/// A location in words, without the world name (which may not be known yet).
pub(super) fn place_word(location: &str) -> String {
    match location {
        "private" => "in a private world".into(),
        "traveling" => "traveling".into(),
        "offline" | "" => "on the website".into(),
        loc => match Location::parse(loc) {
            Some(l) => format!("in {} instance", with_article(&l.access.to_string())),
            None => "in game".into(),
        },
    }
}

pub(super) fn method_label(m: TwoFactorMethod) -> &'static str {
    match m {
        TwoFactorMethod::Totp => "Authenticator app",
        TwoFactorMethod::EmailOtp => "Code sent by email",
        TwoFactorMethod::RecoveryCode => "Recovery code",
    }
}
