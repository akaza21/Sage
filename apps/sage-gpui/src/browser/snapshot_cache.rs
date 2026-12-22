//! Bounded in-RAM LRU snapshot cache and profile-scoped shared cache / scrub registry (`T1.2`).
//! Strictly one-way dependency on `snapshot_disk` (zero cycles).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub(super) use super::snapshot_disk::retain_snapshot_jpeg;
pub use super::snapshot_disk::{
    CachedSnapshotFrame, MAX_DISK_BYTES, MAX_DISK_FILES, MAX_RAM_BYTES, MAX_RAM_ENTRIES,
    MAX_SNAPSHOT_JPEG_BYTES, SnapshotKey, SnapshotRecord, decode_snapshot_record,
    is_cacheable_snapshot_url,
};
use super::snapshot_disk::{
    clear_disk_dir, disk_stats_in, load_pinned_from_disk_in, record_matches,
    remove_origin_disk_entries, remove_pinned_disk_entry, write_pinned_to_disk_in,
};

pub struct BrowserSnapshotCache {
    entries: VecDeque<(SnapshotKey, SnapshotRecord)>,
    ram_bytes: usize,
    disk_dir: Option<PathBuf>,
}

impl BrowserSnapshotCache {
    pub fn new(disk_dir: Option<PathBuf>) -> Self {
        Self {
            entries: VecDeque::new(),
            ram_bytes: 0,
            disk_dir,
        }
    }

    pub fn ram_len(&self) -> usize {
        self.entries.len()
    }
    pub fn ram_bytes(&self) -> usize {
        self.ram_bytes
    }

    pub fn put(&mut self, key: SnapshotKey, record: SnapshotRecord) -> bool {
        if record.jpeg.is_empty()
            || record.jpeg.len() > MAX_SNAPSHOT_JPEG_BYTES
            || !is_cacheable_snapshot_url(&record.url)
        {
            return false;
        }
        self.remove_ram_key(&key);
        let need = record.jpeg.len();
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_RAM_ENTRIES || self.ram_bytes + need > MAX_RAM_BYTES)
        {
            if let Some((_, evicted)) = self.entries.pop_front() {
                self.ram_bytes = self.ram_bytes.saturating_sub(evicted.jpeg.len());
            }
        }
        self.ram_bytes = self.ram_bytes.saturating_add(need);
        self.entries.push_back((key, record));
        true
    }

    fn remove_ram_key(&mut self, key: &SnapshotKey) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.ram_bytes = self.ram_bytes.saturating_sub(old.jpeg.len());
        }
    }

    pub fn lookup(
        &mut self,
        key: &SnapshotKey,
        expected_url_or_origin: &str,
        dark_mode: bool,
    ) -> Option<SnapshotRecord> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key)
            && let Some((k, rec)) = self.entries.remove(pos)
        {
            let matched = record_matches(&k, &rec, expected_url_or_origin, dark_mode);
            let out = matched.then(|| rec.clone());
            self.entries.push_back((k, rec));
            return out;
        }
        if let (SnapshotKey::PinnedApp(app_id), Some(dir)) = (key, self.disk_dir.clone())
            && let Some(rec) =
                load_pinned_from_disk_in(&dir, app_id, expected_url_or_origin, dark_mode)
        {
            let _ = self.put(key.clone(), rec.clone());
            return Some(rec);
        }
        None
    }

    pub fn write_pinned_to_disk(&self, app_id: &str, record: &SnapshotRecord) -> bool {
        self.disk_dir
            .as_deref()
            .is_some_and(|dir| write_pinned_to_disk_in(dir, app_id, record))
    }

    pub fn remove_key(&mut self, key: &SnapshotKey) {
        self.remove_ram_key(key);
        if let (SnapshotKey::PinnedApp(app_id), Some(dir)) = (key, self.disk_dir.as_deref()) {
            remove_pinned_disk_entry(dir, app_id);
        }
    }

    pub fn remove_origin(&mut self, origin: &str) {
        let mut kept = VecDeque::with_capacity(self.entries.len());
        let mut bytes = 0usize;
        for (k, rec) in self.entries.drain(..) {
            if rec.origin != origin {
                bytes += rec.jpeg.len();
                kept.push_back((k, rec));
            }
        }
        self.entries = kept;
        self.ram_bytes = bytes;
        if let Some(dir) = self.disk_dir.as_deref() {
            remove_origin_disk_entries(dir, origin);
        }
    }

    pub fn clear_all(&mut self) {
        self.entries.clear();
        self.ram_bytes = 0;
        if let Some(dir) = self.disk_dir.as_deref() {
            clear_disk_dir(dir);
        }
    }

    pub fn disk_stats(&self) -> (usize, usize) {
        self.disk_dir.as_deref().map_or((0, 0), disk_stats_in)
    }
}

static SNAPSHOT_CACHES: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<BrowserSnapshotCache>>>>> =
    OnceLock::new();

pub(crate) fn shared_snapshot_cache(profile_dir: &Path) -> Arc<Mutex<BrowserSnapshotCache>> {
    let map = SNAPSHOT_CACHES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = g.get(profile_dir) {
        return Arc::clone(existing);
    }
    if g.len() >= 8
        && let Some(first) = g.keys().next().cloned()
    {
        g.remove(&first);
    }
    let dir = profile_dir.join("browser-snapshots");
    let cache = Arc::new(Mutex::new(BrowserSnapshotCache::new(Some(dir))));
    g.insert(profile_dir.to_path_buf(), Arc::clone(&cache));
    cache
}

pub(crate) fn scrub_pinned_app_snapshot(profile_dir: &Path, app_id: &str) {
    shared_snapshot_cache(profile_dir)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove_key(&SnapshotKey::PinnedApp(app_id.to_owned()));
}

pub(crate) fn scrub_origin_snapshots(origin: &str) {
    let Some(map) = SNAPSHOT_CACHES.get() else {
        return;
    };
    let caches: Vec<_> = map
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    for cache in caches {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove_origin(origin);
    }
}

pub(crate) fn scrub_profile_snapshots(browser_profile_dir: &Path) {
    let root =
        if browser_profile_dir.file_name().and_then(|n| n.to_str()) == Some("browser-profile") {
            browser_profile_dir.parent().unwrap_or(browser_profile_dir)
        } else {
            browser_profile_dir
        };
    shared_snapshot_cache(root)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear_all();
    clear_disk_dir(&root.join("browser-snapshots"));
    if root != browser_profile_dir {
        clear_disk_dir(&browser_profile_dir.join("browser-snapshots"));
    }
}
