pub(crate) mod cipher;
pub mod clipboard;
pub(crate) mod csv_import;
#[cfg(test)]
mod csv_tests;
pub mod file_identity;
pub(crate) mod imported_file;
pub(crate) mod key_store;
pub mod origin;
pub mod secret;
pub mod state;
pub mod store;
#[cfg(test)]
mod tests;
pub(crate) mod vault_lock;

pub use state::PasswordsState;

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
    Storage(#[from] sage_workbench_store::browser_credentials::CredentialDbError),
    #[error("Saved password storage failed: {0}")]
    Io(#[from] std::io::Error),
}

pub type VaultResult<T> = Result<T, VaultError>;

pub trait Cancellation {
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
