use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use sage_core::sync::lock;

pub struct ProbeCache<T> {
    entries: Mutex<Vec<([u8; 32], Instant, T)>>,
    capacity: usize,
}

impl<T> ProbeCache<T> {
    pub const fn new(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            capacity,
        }
    }

    pub fn read<R>(
        &self,
        digest: [u8; 32],
        read: impl FnOnce(&T, Duration) -> Option<R>,
    ) -> Option<R> {
        let entries = lock(&self.entries);
        let (_, at, found) = entries.iter().find(|(key, ..)| *key == digest)?;
        read(found, at.elapsed())
    }

    pub fn store(&self, digest: [u8; 32], found: T) {
        let mut entries = lock(&self.entries);
        let entry = (digest, Instant::now(), found);
        if let Some(existing) = entries.iter_mut().find(|(key, ..)| *key == digest) {
            *existing = entry;
            return;
        }
        if entries.len() >= self.capacity {
            entries.remove(0);
        }
        entries.push(entry);
    }

    pub fn forget(&self, digest: [u8; 32]) {
        lock(&self.entries).retain(|(key, ..)| *key != digest);
    }

    pub fn clear(&self) {
        lock(&self.entries).clear();
    }
}

pub fn known_or_probe<R>(
    probing: &Mutex<()>,
    known: impl Fn() -> Option<R>,
    probe: impl FnOnce() -> R,
) -> R {
    if let Some(known) = known() {
        return known;
    }
    let _probing = lock(probing);
    known().unwrap_or_else(probe)
}
