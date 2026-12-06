use std::{
    collections::{HashSet, hash_map::RandomState},
    hash::BuildHasher,
    sync::{Mutex, OnceLock, PoisonError},
};

use super::{ItemRow, StoreError};

const MAX_VERIFIED_PAYLOADS: usize = 16_384;

#[cfg(test)]
thread_local! {
    pub(super) static DIGEST_COMPUTATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct VerifiedPayloads {
    state: RandomState,
    keys: Mutex<HashSet<u64>>,
}

fn verified_payloads() -> &'static VerifiedPayloads {
    static VERIFIED: OnceLock<VerifiedPayloads> = OnceLock::new();
    VERIFIED.get_or_init(|| VerifiedPayloads {
        state: RandomState::new(),
        keys: Mutex::new(HashSet::new()),
    })
}

fn corrupt() -> StoreError {
    StoreError::Corrupt("item payload integrity")
}

fn length_matches(row: &ItemRow) -> bool {
    usize::try_from(row.payload_bytes).is_ok_and(|bytes| bytes == row.payload_json.len())
}

pub(crate) fn verify_payload_digest(row: &ItemRow) -> Result<(), StoreError> {
    #[cfg(test)]
    DIGEST_COMPUTATIONS.with(|count| count.set(count.get() + 1));
    if !length_matches(row)
        || super::super::facts::hex_digest(row.payload_json.as_bytes()) != row.payload_digest
    {
        return Err(corrupt());
    }
    Ok(())
}

pub(super) fn admit_payload(row: &ItemRow) -> Result<(), StoreError> {
    if !length_matches(row) {
        return Err(corrupt());
    }
    let verified = verified_payloads();
    let key = verified.state.hash_one((
        row.project_id.as_str(),
        row.chat_id.as_str(),
        row.id.as_str(),
        row.revision,
        row.updated_at,
        row.payload_bytes,
        row.payload_digest.as_str(),
    ));
    let known = verified
        .keys
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&key);
    if known {
        return Ok(());
    }
    verify_payload_digest(row)?;
    let mut keys = verified.keys.lock().unwrap_or_else(PoisonError::into_inner);
    if keys.len() >= MAX_VERIFIED_PAYLOADS {
        keys.clear();
    }
    keys.insert(key);
    Ok(())
}
