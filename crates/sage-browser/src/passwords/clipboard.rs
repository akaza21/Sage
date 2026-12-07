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
pub mod windows;
#[cfg(windows)]
pub use windows::{clear_due, copy_concealed};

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

#[cfg(not(windows))]
pub fn clear_due(_pending: &PendingClear, _generation: Option<u64>) -> VaultResult<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{
        CopiedText, PendingClear, VaultError, VaultResult, clear_with_retries, expire,
        fingerprint_then_write, random_salt, write_and_track,
    };

    struct Clipboard {
        text: Vec<u8>,
        busy: usize,
        replacement: Option<Vec<u8>>,
    }

    impl Clipboard {
        fn holding(text: &[u8]) -> Self {
            Self {
                text: text.to_vec(),
                busy: 0,
                replacement: None,
            }
        }

        fn copy(&mut self, pending: &PendingClear, text: &[u8]) -> u64 {
            write_and_track(pending, text, random_salt, |text| {
                self.text = text.to_vec();
                Ok(())
            })
            .unwrap()
        }

        fn clear_due(
            &mut self,
            pending: &PendingClear,
            generation: Option<u64>,
        ) -> VaultResult<()> {
            if self.busy > 0 {
                self.busy -= 1;
                if let Some(text) = self.replacement.take() {
                    self.text = text;
                }
                return Err(VaultError::Invalid("The clipboard is busy."));
            }
            pending.clear_due(generation, |copied| {
                if copied.matches(&self.text) {
                    self.text.clear();
                }
                Ok(())
            })
        }
    }

    #[test]
    fn expiry_clears_a_password_when_a_busy_clipboard_becomes_free() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"");
        let generation = clipboard.copy(&pending, b"secret");
        clipboard.busy = 1;
        clear_with_retries(|| clipboard.clear_due(&pending, Some(generation))).unwrap();
        assert!(clipboard.text.is_empty());
    }

    #[test]
    fn expiry_reports_failure_when_the_clipboard_stays_busy() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"");
        let generation = clipboard.copy(&pending, b"secret");
        clipboard.busy = usize::MAX;
        let mut warning = String::new();
        let ((), log) = sage_test_support::test_diagnostics::capture_diagnostics(|| {
            expire(
                || clipboard.clear_due(&pending, Some(generation)),
                |message| warning = message.to_owned(),
            );
        });
        assert_eq!(
            warning,
            "Sage could not clear the copied password from the clipboard. Copy something else now to replace it."
        );
        assert_eq!(clipboard.text, b"secret");
        assert!(log.contains("Password clipboard expiry failed"));
        assert!(log.contains("The clipboard is busy."));
        assert!(!log.contains("secret"));
        clipboard.busy = 0;
        clipboard.clear_due(&pending, None).unwrap();
        assert!(clipboard.text.is_empty());
    }

    #[test]
    fn expiry_leaves_another_programs_newer_copy_untouched_after_a_busy_attempt() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"");
        let generation = clipboard.copy(&pending, b"secret");
        clipboard.busy = 1;
        clipboard.replacement = Some(b"new copy".to_vec());
        clear_with_retries(|| clipboard.clear_due(&pending, Some(generation))).unwrap();
        assert_eq!(clipboard.text, b"new copy");
    }

    #[test]
    fn an_earlier_copys_timer_never_clears_a_later_copy() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"");
        let first = clipboard.copy(&pending, b"secret");
        let second = clipboard.copy(&pending, b"secret");
        clipboard.clear_due(&pending, Some(first)).unwrap();
        assert_eq!(clipboard.text, b"secret");
        clipboard.clear_due(&pending, Some(second)).unwrap();
        assert!(clipboard.text.is_empty());
    }

    #[test]
    fn quitting_right_after_the_write_clears_the_copied_password() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"older");
        clipboard.copy(&pending, b"secret");
        clipboard.clear_due(&pending, None).unwrap();
        assert!(clipboard.text.is_empty());
    }

    #[test]
    fn quitting_after_the_timer_cleared_leaves_a_later_copy_by_another_program() {
        let pending = PendingClear::default();
        let mut clipboard = Clipboard::holding(b"");
        let generation = clipboard.copy(&pending, b"secret");
        clipboard.clear_due(&pending, Some(generation)).unwrap();
        clipboard.text = b"secret".to_vec();
        clipboard.clear_due(&pending, None).unwrap();
        assert_eq!(clipboard.text, b"secret");
    }

    fn copied(text: &[u8]) -> CopiedText {
        fingerprint_then_write(text, random_salt, |_| Ok(())).unwrap()
    }

    #[test]
    fn a_failed_salt_draw_writes_nothing() {
        let wrote = Cell::new(false);
        let result = fingerprint_then_write(
            b"p\0w\0\0\0",
            |_| Err(VaultError::Random),
            |_| {
                wrote.set(true);
                Ok(())
            },
        );
        assert!(matches!(result, Err(VaultError::Random)));
        assert!(!wrote.get());
    }

    #[test]
    fn only_the_exact_copied_text_matches() {
        let copied = copied(b"p\0w\0\0\0");
        assert_eq!(copied.len(), 6);
        assert!(copied.matches(b"p\0w\0\0\0"));
        assert!(!copied.matches(b"p\0x\0\0\0"));
        assert!(!copied.matches(b"p\0w\0"));
        assert!(!copied.matches(b"p\0w\0x\0"));
        assert!(!copied.matches(b"p\0w\0\0\0\0\0"));
    }
}
