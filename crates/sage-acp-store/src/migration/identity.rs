use sha2::{Digest, Sha256};

pub(crate) fn legacy_binding_digest(binding_id: &str, harness_version: &Option<String>) -> String {
    let mut hash = Sha256::new();
    hash.update(b"sage-legacy-binding-v1\0");
    hash.update([1]);
    hash.update((binding_id.len() as u64).to_be_bytes());
    hash.update(binding_id.as_bytes());
    match harness_version {
        Some(version) => {
            hash.update([1]);
            hash.update((version.len() as u64).to_be_bytes());
            hash.update(version.as_bytes());
        }
        None => {
            hash.update([0]);
            hash.update(0_u64.to_be_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

pub(super) fn legacy_turn_id(session_id: &str, first_sequence: i64, last_sequence: i64) -> String {
    let mut hash = Sha256::new();
    hash.update(b"sage-legacy-turn-v1\0");
    hash.update((session_id.len() as u64).to_be_bytes());
    hash.update(session_id.as_bytes());
    hash.update(first_sequence.to_be_bytes());
    hash.update(last_sequence.to_be_bytes());
    format!("legacy-turn-{:x}", hash.finalize())
}

pub(super) fn hex_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
