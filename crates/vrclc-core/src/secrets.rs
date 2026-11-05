//! Where the VRChat login cookies are kept between runs.
//!
//! The system keyring (Secret Service: KWallet on KDE, GNOME Keyring elsewhere) is used
//! when one is running. Desktops without one get a file only the user can read
//! (`$XDG_DATA_HOME/vrc-lc/session.json`, mode 0600); the app says so, because that file
//! isn't encrypted. The password itself is never stored, only the session cookies.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use secret_service::{EncryptionType, SecretService};

use crate::api::SessionTokens;

const LABEL: &str = "VRC-LC VRChat sign-in";

fn attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", "vrc-lc"), ("purpose", "vrchat-session")])
}

#[derive(Debug)]
pub enum SecretError {
    Keyring(secret_service::Error),
    File(std::io::Error),
    Corrupt(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::Keyring(e) => write!(f, "keyring error: {e}"),
            SecretError::File(e) => write!(f, "can't use the sign-in file: {e}"),
            SecretError::Corrupt(e) => write!(f, "saved sign-in is unreadable: {e}"),
        }
    }
}

impl std::error::Error for SecretError {}

impl From<secret_service::Error> for SecretError {
    fn from(e: secret_service::Error) -> Self {
        SecretError::Keyring(e)
    }
}

impl From<std::io::Error> for SecretError {
    fn from(e: std::io::Error) -> Self {
        SecretError::File(e)
    }
}

#[derive(Debug, Clone)]
pub enum SecretStore {
    /// The desktop's Secret Service keyring.
    Keyring,
    /// A private file, for desktops without a keyring.
    File(PathBuf),
    /// Kept in memory only; for tests and when nothing else works.
    Memory(Arc<Mutex<Option<SessionTokens>>>),
}

impl SecretStore {
    /// The keyring if one answers, otherwise the private file.
    pub async fn detect() -> SecretStore {
        if SecretService::connect(EncryptionType::Dh).await.is_ok() {
            return SecretStore::Keyring;
        }
        match default_file() {
            Some(path) => SecretStore::File(path),
            None => SecretStore::memory(),
        }
    }

    pub fn memory() -> SecretStore {
        SecretStore::Memory(Arc::new(Mutex::new(None)))
    }

    /// For the settings screen: where the sign-in is kept.
    pub fn describe(&self) -> &'static str {
        match self {
            SecretStore::Keyring => "your system keyring",
            SecretStore::File(_) => "a private file (no system keyring found; the file isn't encrypted)",
            SecretStore::Memory(_) => "memory only (you'll sign in again next time)",
        }
    }

    pub async fn load(&self) -> Result<Option<SessionTokens>, SecretError> {
        let bytes = match self {
            SecretStore::Keyring => {
                let ss = SecretService::connect(EncryptionType::Dh).await?;
                let found = ss.search_items(attributes()).await?;
                let item = match (found.unlocked.into_iter().next(), found.locked.into_iter().next()) {
                    (Some(item), _) => item,
                    // Unlocking may ask the user for their keyring password; that's expected.
                    (None, Some(item)) => {
                        item.unlock().await?;
                        item
                    }
                    (None, None) => return Ok(None),
                };
                item.get_secret().await?
            }
            SecretStore::File(path) => match std::fs::read(path) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            },
            SecretStore::Memory(m) => return Ok(m.lock().unwrap().clone()),
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|e| SecretError::Corrupt(e.to_string()))
    }

    pub async fn save(&self, tokens: &SessionTokens) -> Result<(), SecretError> {
        let bytes = serde_json::to_vec(tokens).expect("tokens serialize");
        match self {
            SecretStore::Keyring => {
                let ss = SecretService::connect(EncryptionType::Dh).await?;
                let collection = ss.get_default_collection().await?;
                collection.ensure_unlocked().await?;
                collection.create_item(LABEL, attributes(), &bytes, true, "application/json").await?;
            }
            SecretStore::File(path) => write_private(path, &bytes)?,
            SecretStore::Memory(m) => *m.lock().unwrap() = Some(tokens.clone()),
        }
        Ok(())
    }

    /// Forgets the saved sign-in (signing out).
    pub async fn clear(&self) -> Result<(), SecretError> {
        match self {
            SecretStore::Keyring => {
                let ss = SecretService::connect(EncryptionType::Dh).await?;
                let found = ss.search_items(attributes()).await?;
                for item in found.unlocked.iter().chain(found.locked.iter()) {
                    item.delete().await?;
                }
            }
            SecretStore::File(path) => match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
            SecretStore::Memory(m) => *m.lock().unwrap() = None,
        }
        Ok(())
    }
}

fn default_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("vrc-lc/session.json"))
}

/// Writes a file readable only by the user, replacing any old one in one step.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tokens() -> SessionTokens {
        SessionTokens { auth: Some("authcookie_1".into()), two_factor_auth: Some("tfa_2".into()) }
    }

    #[tokio::test]
    async fn memory_store_round_trip() {
        let store = SecretStore::memory();
        assert_eq!(store.load().await.unwrap(), None);
        store.save(&tokens()).await.unwrap();
        assert_eq!(store.load().await.unwrap(), Some(tokens()));
        store.clear().await.unwrap();
        assert_eq!(store.load().await.unwrap(), None);
    }

    #[tokio::test]
    async fn file_store_is_private_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("vrclc-secrets-test-{}", std::process::id()));
        let path = dir.join("session.json");
        let store = SecretStore::File(path.clone());
        assert_eq!(store.load().await.unwrap(), None);
        store.save(&tokens()).await.unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(store.load().await.unwrap(), Some(tokens()));
        store.clear().await.unwrap();
        store.clear().await.unwrap(); // clearing twice is fine
        assert_eq!(store.load().await.unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
