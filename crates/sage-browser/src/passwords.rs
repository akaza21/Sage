pub(crate) mod cipher;
pub(crate) mod clipboard;
pub(crate) mod confirm;
pub(crate) mod csv_import;
pub(crate) mod file_identity;
pub(crate) mod imported_file;
pub(crate) mod key_store;
pub(crate) mod origin;
pub(crate) mod secret;
pub(crate) mod state;
pub(crate) mod store;
#[cfg(test)]
mod tests;
pub(crate) mod vault_lock;

const MAX_USERNAME_BYTES: usize = 4 * 1024;
const MAX_PASSWORD_BYTES: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("Saved passwords are available only on Windows for now.")]
    Unsupported,
    #[error(
        "Saved passwords can't be read because the key that protects them is missing or belongs to another Windows account. Delete all saved passwords to start again."
    )]
    KeyLost,
    #[error("That saved password no longer exists.")]
    NotFound,
    #[error("A saved password is damaged and can't be read.")]
    Corrupt,
    #[error("Another saved password already uses that username for this site.")]
    Duplicate,
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Import(&'static str),
    #[error(
        "The imported file has been changed or replaced since the import, so Sage left it in place."
    )]
    ImportedFileChanged,
    #[error("The import was cancelled; nothing was saved.")]
    Cancelled,
    #[error("Set up Windows Hello to show or copy saved passwords.")]
    ConfirmationUnavailable,
    #[error("Windows didn't confirm it's you, so the password stays hidden.")]
    NotConfirmed,
    #[error("Sage could not generate a random key.")]
    Random,
    #[error("Saved password storage failed: {0}")]
    Storage(#[from] sage_workbench_store::CredentialDbError),
    #[error("Saved password storage failed: {0}")]
    Io(#[from] std::io::Error),
}

pub type VaultResult<T> = Result<T, VaultError>;

pub(crate) trait Cancellation {
    fn cancelled(&self) -> bool;

    fn commit(&self, write: impl FnOnce() -> VaultResult<()>) -> VaultResult<()>
    where
        Self: Sized,
    {
        if self.cancelled() {
            return Err(VaultError::Cancelled);
        }
        write()
    }
}

impl Cancellation for std::sync::atomic::AtomicBool {
    fn cancelled(&self) -> bool {
        self.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Minimal typed Bitwarden `bw list items` record (skips passwords, TOTP, and notes).
#[derive(serde::Deserialize)]
pub struct BwListItem {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub login: Option<BwLogin>,
}

#[derive(serde::Deserialize)]
pub struct BwLogin {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub uris: Option<Vec<BwUri>>,
}

#[derive(serde::Deserialize)]
pub struct BwUri {
    #[serde(default)]
    pub uri: Option<String>,
}

/// Minimal typed 1Password `op item list` record.
#[derive(serde::Deserialize)]
pub struct OpListItem {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub additional_information: Option<String>,
    #[serde(default)]
    pub urls: Option<Vec<OpUrl>>,
}

#[derive(serde::Deserialize)]
pub struct OpUrl {
    #[serde(default)]
    pub href: Option<String>,
}

/// Minimal typed 1Password `op item get --fields label=password --reveal --format json` field.
#[derive(serde::Deserialize)]
pub struct OpFieldValue {
    #[serde(default)]
    pub value: Option<secret::Secret>,
}

/// Minimal typed `rbw get --raw` record (skips TOTP, notes, and custom fields).
#[derive(serde::Deserialize)]
pub struct RbwRawItem {
    #[serde(default)]
    pub password: Option<secret::Secret>,
    #[serde(default)]
    pub uris: Option<Vec<RbwUriEntry>>,
    #[serde(default)]
    pub data: Option<RbwRawData>,
}

#[derive(serde::Deserialize)]
pub struct RbwRawData {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<secret::Secret>,
    #[serde(default)]
    pub uris: Option<Vec<RbwUriEntry>>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
pub enum RbwUriEntry {
    Obj { uri: Option<String> },
    Str(String),
}

impl RbwUriEntry {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Obj { uri } => uri.as_deref(),
            Self::Str(s) => Some(s.as_str()),
        }
    }
}

impl OpListItem {
    pub fn matching_account(&self, matches: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
        let id = self.id.as_deref()?;
        let ok = self
            .urls
            .as_deref()?
            .iter()
            .filter_map(|u| u.href.as_deref())
            .any(matches);
        let user = self
            .additional_information
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.title.as_deref())
            .unwrap_or("");
        ok.then_some((id, user))
    }
}

impl BwListItem {
    pub fn matching_account(&self, matches: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
        let (id, login) = (self.id.as_deref()?, self.login.as_ref()?);
        let ok = login
            .uris
            .as_deref()?
            .iter()
            .filter_map(|u| u.uri.as_deref())
            .any(matches);
        ok.then_some((id, login.username.as_deref().unwrap_or("")))
    }
}

impl RbwRawItem {
    pub fn has_matching_uri(&self, matches: impl Fn(&str) -> bool) -> bool {
        self.data
            .as_ref()
            .and_then(|d| d.uris.as_deref())
            .into_iter()
            .flatten()
            .chain(self.uris.as_deref().into_iter().flatten())
            .filter_map(RbwUriEntry::as_str)
            .any(matches)
    }

    pub fn into_credentials(self, fallback_user: &str) -> Option<(String, secret::Secret)> {
        let user = self
            .data
            .as_ref()
            .and_then(|d| d.username.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_user)
            .to_owned();
        let pw = self
            .data
            .and_then(|d| d.password)
            .or(self.password)
            .filter(|s| !s.expose().is_empty())?;
        Some((user, pw))
    }
}
