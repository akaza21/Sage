use std::{
    collections::{HashSet, hash_map::RandomState},
    hash::BuildHasher,
    sync::{Mutex, OnceLock, PoisonError},
};

use super::{ItemRow, StoreError};

const MAX_VERIFIED_PAYLOADS: usize = 16_384;

struct VerifiedPayloads {
    state: RandomState,
    generations: Mutex<Generations>,
}

struct Generations {
    capacity: usize,
    current: HashSet<u64>,
    previous: HashSet<u64>,
}

impl Generations {
    fn new(total: usize) -> Self {
        Self {
            capacity: (total / 2).max(1),
            current: HashSet::new(),
            previous: HashSet::new(),
        }
    }

    fn admit_known(&mut self, key: u64) -> bool {
        if self.current.contains(&key) {
            return true;
        }
        if self.previous.remove(&key) {
            self.insert(key);
            return true;
        }
        false
    }

    fn insert(&mut self, key: u64) {
        if self.current.len() >= self.capacity {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key);
    }
}

fn verified_payloads() -> &'static VerifiedPayloads {
    static VERIFIED: OnceLock<VerifiedPayloads> = OnceLock::new();
    VERIFIED.get_or_init(|| VerifiedPayloads {
        state: RandomState::new(),
        generations: Mutex::new(Generations::new(MAX_VERIFIED_PAYLOADS)),
    })
}

fn corrupt() -> StoreError {
    StoreError::Corrupt("item payload integrity")
}

fn length_matches(row: &ItemRow) -> bool {
    usize::try_from(row.payload_bytes).is_ok_and(|bytes| bytes == row.payload_json.len())
}

pub(crate) fn verify_payload_digest(row: &ItemRow) -> Result<(), StoreError> {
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
    let mut generations = verified
        .generations
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if generations.admit_known(key) {
        return Ok(());
    }
    drop(generations);
    verify_payload_digest(row)?;
    verified
        .generations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Generations;

    #[test]
    fn a_reread_key_outlives_the_oldest_generation() {
        let mut generations = Generations::new(8);
        for key in 0..4 {
            generations.insert(key);
        }
        generations.insert(4);
        assert!(generations.admit_known(0));
        for key in 5..8 {
            generations.insert(key);
        }
        for (key, known) in [(0, true), (7, true), (1, false), (3, false)] {
            assert_eq!(generations.admit_known(key), known, "{key}");
        }
    }
}
