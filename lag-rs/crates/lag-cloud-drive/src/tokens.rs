//! Where a signed-in account's tokens live (spec §9): Windows `%LOCALAPPDATA%\Lag\cloud\<account>.token`, encrypted
//! with DPAPI for the current user; Linux the desktop's keyring (vault.rs). Never in settings.json, never in logs.
use crate::oauth::Tokens;
use crate::vault::Vault;
use lag_cloud::AccountId;
use std::io;
use std::path::PathBuf;

pub struct TokenStore {
    vault: Vault,
}

impl TokenStore {
    pub fn new(place: impl Into<PathBuf>) -> Self {
        Self { vault: Vault::new(place) }
    }

    pub fn for_user() -> Option<Self> {
        #[cfg(windows)]
        return std::env::var_os("LOCALAPPDATA").map(|p| Self::new(std::path::Path::new(&p).join("Lag").join("cloud")));
        #[cfg(target_os = "linux")]
        Some(Self::new("cloud"))
    }

    fn name(account: &AccountId, kind: &str) -> String {
        let name: String =
            account.as_str().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        format!("{name}.{kind}")
    }

    pub fn save(&self, account: &AccountId, tokens: &Tokens) -> io::Result<()> {
        self.vault.put(&Self::name(account, "token"), &serde_json::to_string(tokens).map_err(io::Error::other)?)
    }

    /// None if the account was never signed in here (or what is stored cannot be read, e.g. a file copied from
    /// another PC or Windows user: sign in again).
    pub fn load(&self, account: &AccountId) -> Option<Tokens> {
        let stored = self.vault.get(&Self::name(account, "token"));
        match stored.and_then(|json| json.map(|j| serde_json::from_str(&j).map_err(io::Error::other)).transpose()) {
            Ok(tokens) => tokens,
            Err(_) => {
                log::warn!("[Cloud] stored sign-in for {account} cannot be read; sign in again");
                None
            }
        }
    }

    pub fn forget(&self, account: &AccountId) {
        self.vault.remove(&Self::name(account, "token"));
        self.vault.remove(&Self::name(account, "secret"));
    }

    /// A password (WebDAV app password), kept the same way, next to where tokens would be.
    pub fn save_secret(&self, account: &AccountId, secret: &str) -> io::Result<()> {
        self.vault.put(&Self::name(account, "secret"), secret)
    }

    pub fn load_secret(&self, account: &AccountId) -> Option<String> {
        self.vault.get(&Self::name(account, "secret")).ok()?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use lag_cloud::ProviderKind;

    #[test]
    fn tokens_are_stored_encrypted_and_come_back() {
        let dir = std::env::temp_dir().join(format!("lag-token-test-{}", std::process::id()));
        let store = TokenStore::new(&dir);
        let account = AccountId::new(ProviderKind::GoogleDrive, "1234");
        let tokens = Tokens {
            access_token: "at".into(),
            refresh_token: "very-secret-refresh-token".into(),
            expires_at: Utc::now(),
            sub: "1234".into(),
            email: "me@example.com".into(),
        };
        store.save(&account, &tokens).unwrap();
        #[cfg(windows)]
        {
            let raw = std::fs::read(dir.join("gdrive_1234.token")).unwrap();
            assert!(!String::from_utf8_lossy(&raw).contains("very-secret"), "never in plain text");
        }
        assert_eq!(store.load(&account), Some(tokens));
        #[cfg(windows)]
        {
            std::fs::write(dir.join("gdrive_1234.token"), b"garbage").unwrap();
            assert_eq!(store.load(&account), None, "unreadable = sign in again");
        }
        store.save_secret(&account, "app-password").unwrap();
        assert_eq!(store.load_secret(&account).as_deref(), Some("app-password"));
        #[cfg(windows)]
        assert!(
            !String::from_utf8_lossy(&std::fs::read(dir.join("gdrive_1234.secret")).unwrap()).contains("app-password")
        );
        #[cfg(target_os = "linux")]
        assert!(!dir.exists(), "nothing of it touches the disk");
        store.forget(&account);
        assert_eq!(store.load(&account), None);
        assert_eq!(store.load_secret(&account), None, "disconnecting forgets the password too");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
