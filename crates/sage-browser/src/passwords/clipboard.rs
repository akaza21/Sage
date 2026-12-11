use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use sha2::{Digest, Sha256};

use super::{VaultError, VaultResult};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);
pub(crate) const CLEAR_FAILED: &str = "Sage could not clear the copied password from the clipboard. Copy something else now to replace it.";
const SALT_LEN: usize = 16;

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows::clear_due;

#[derive(Clone)]
pub struct CopiedText {
    salt: [u8; SALT_LEN],
    digest: [u8; 32],
    len: usize,
}

#[derive(Default)]
pub struct PendingClear(Mutex<Slot>);

#[derive(Default)]
struct Slot {
    generation: u64,
    due: Option<CopiedText>,
}

impl PendingClear {
    fn track(&self, copied: CopiedText) -> u64 {
        let mut slot = self.slot();
        slot.generation += 1;
        slot.due = Some(copied);
        slot.generation
    }

    pub fn clear_due(
        &self,
        generation: Option<u64>,
        clear: impl FnOnce(&CopiedText) -> VaultResult<()>,
    ) -> VaultResult<()> {
        let mut slot = self.slot();
        if generation.is_some_and(|generation| generation != slot.generation) {
            return Ok(());
        }
        let Some(copied) = &slot.due else {
            return Ok(());
        };
        clear(copied)?;
        slot.due = None;
        Ok(())
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn clear_with_retries(mut attempt: impl FnMut() -> VaultResult<()>) -> VaultResult<()> {
    let mut result = attempt();
    for backoff_ms in [100, 200, 400] {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(backoff_ms));
        result = attempt();
    }
    result
}

pub fn expire(attempt: impl FnMut() -> VaultResult<()>, warn: impl FnOnce(&str)) {
    if let Err(error) = clear_with_retries(attempt) {
        report_failure(&error.to_string(), warn);
    }
}

pub fn report_failure(cause: &str, warn: impl FnOnce(&str)) {
    tracing::error!(cause, "Password clipboard expiry failed");
    warn(CLEAR_FAILED);
}

fn fingerprint(salt: &[u8; SALT_LEN], text: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(salt)
        .chain_update(text)
        .finalize()
        .into()
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows build and tests use it")
)]
fn fingerprint_then_write(
    text: &[u8],
    draw_salt: impl FnOnce(&mut [u8; SALT_LEN]) -> VaultResult<()>,
    write: impl FnOnce(&[u8]) -> VaultResult<()>,
) -> VaultResult<CopiedText> {
    let mut salt = [0; SALT_LEN];
    draw_salt(&mut salt)?;
    let copied = CopiedText {
        digest: fingerprint(&salt, text),
        salt,
        len: text.len(),
    };
    write(text)?;
    Ok(copied)
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows build and tests use it")
)]
fn write_and_track(
    pending: &PendingClear,
    text: &[u8],
    draw_salt: impl FnOnce(&mut [u8; SALT_LEN]) -> VaultResult<()>,
    write: impl FnOnce(&[u8]) -> VaultResult<()>,
) -> VaultResult<u64> {
    fingerprint_then_write(text, draw_salt, write).map(|copied| pending.track(copied))
}

#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows build and tests use it")
)]
fn random_salt(salt: &mut [u8; SALT_LEN]) -> VaultResult<()> {
    getrandom::fill(salt).map_err(|_| VaultError::Random)
}

impl CopiedText {
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows build and tests use it")
    )]
    fn len(&self) -> usize {
        self.len
    }

    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows build and tests use it")
    )]
    fn matches(&self, held: &[u8]) -> bool {
        held.len() == self.len && fingerprint(&self.salt, held) == self.digest
    }
}

#[cfg(windows)]
pub fn copy_concealed_for_hwnd(
    raw_hwnd: isize,
    password: super::secret::Secret,
    pending: &PendingClear,
) -> VaultResult<u64> {
    if raw_hwnd == 0 {
        return Err(VaultError::Io(std::io::Error::other(
            "Invalid clipboard owner window.",
        )));
    }
    let owner = ::windows::Win32::Foundation::HWND(raw_hwnd as *mut core::ffi::c_void);
    windows::copy_concealed(owner, password, pending)
}

#[cfg(not(windows))]
pub fn clear_due(_pending: &PendingClear, _generation: Option<u64>) -> VaultResult<()> {
    Ok(())
}
