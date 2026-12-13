use std::io::Write;

use sha2::{Digest, Sha256};

use crate::adapter_pump::{JournalRejectReason, PumpJournalError};
use sage_acp_protocol::intent::NormalizedPayload;
use sage_core::limits::LIMITS;

#[cfg(test)]
std::thread_local! {
    static VERIFY_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn record_verify() {
    VERIFY_COUNT.with(|count| count.set(count.get().saturating_add(1)));
}

#[derive(Default)]
pub(super) struct CountingDigest {
    bytes: usize,
    digest: Sha256,
}

impl CountingDigest {
    pub(super) fn matched(self, expected: &str) -> Option<usize> {
        (self.bytes <= LIMITS.wire.normalized_item_bytes as usize
            && hex(&self.digest.finalize()) == expected)
            .then_some(self.bytes)
    }
}

impl Write for CountingDigest {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|total| *total <= LIMITS.wire.normalized_item_bytes as usize)
            .ok_or_else(|| std::io::Error::other("normalized payload capacity"))?;
        self.digest.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn verify_payload(
    payload: &NormalizedPayload,
    expected_digest: &str,
) -> Result<usize, PumpJournalError> {
    #[cfg(test)]
    record_verify();
    let mut sink = CountingDigest::default();
    if let Err(error) = serde_json::to_writer(&mut sink, payload) {
        let reason = if error.is_io() {
            JournalRejectReason::PayloadTooLarge
        } else {
            JournalRejectReason::ScopeOrShape
        };
        return Err(PumpJournalError::Rejected(reason));
    }
    sink.matched(expected_digest)
        .ok_or(PumpJournalError::Rejected(JournalRejectReason::Corrupt))
}
