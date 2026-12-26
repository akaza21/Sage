use sage_acp_protocol::intent::NormalizedPayload;
use sage_core::limits::LIMITS;
use sha2::{Digest, Sha256};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The digest of `contents`, or nothing when they are not `length` bytes long.
pub(crate) fn sha256_of(contents: impl std::io::Read, length: u64) -> Option<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut contents = std::io::BufReader::with_capacity(
        64 * 1024,
        std::io::Read::take(contents, length.saturating_add(1)),
    );
    let read = std::io::copy(&mut contents, &mut digest).ok()?;
    (read == length).then(|| digest.finalize().into())
}

pub fn digest_from_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut digest = [0; 32];
    for (byte, pair) in digest.iter_mut().zip(hex.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(digest)
}

pub struct PayloadMeasurement {
    pub digest: String,
    pub bytes: usize,
}

pub struct PayloadWriter {
    bytes: usize,
    maximum: usize,
    digest: Sha256,
    retained: Option<Vec<u8>>,
}

impl PayloadWriter {
    pub fn new(maximum: usize, retain: bool) -> Self {
        Self {
            bytes: 0,
            maximum,
            digest: Sha256::new(),
            retained: retain.then(Vec::new),
        }
    }

    pub fn finish(self) -> Option<(Option<String>, PayloadMeasurement)> {
        let json = self.retained.map(String::from_utf8).transpose().ok()?;
        Some((
            json,
            PayloadMeasurement {
                digest: hex(&self.digest.finalize()),
                bytes: self.bytes,
            },
        ))
    }
}

impl std::io::Write for PayloadWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let next = self
            .bytes
            .checked_add(bytes.len())
            .filter(|next| *next <= self.maximum)
            .ok_or_else(|| std::io::Error::other("normalized payload capacity"))?;
        if let Some(retained) = self.retained.as_mut() {
            if retained.capacity() < next {
                let doubled = retained.capacity().saturating_mul(2).max(1024);
                let target = next.max(doubled).min(self.maximum);
                retained
                    .try_reserve_exact(target - retained.capacity())
                    .map_err(|_| std::io::Error::other("normalized payload allocation"))?;
            }
            retained.extend_from_slice(bytes);
        }
        self.digest.update(bytes);
        self.bytes = next;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn permission_payload_fits(payload: &NormalizedPayload) -> bool {
    let mut writer = PayloadWriter::new(LIMITS.wire.permission_payload_bytes as usize, false);
    serde_json::to_writer(&mut writer, payload).is_ok()
}
