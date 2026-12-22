//! Bounded in-RAM LRU snapshot cache and profile-scoped shared cache / scrub registry (`T1.2`).
//! Strictly one-way dependency on `snapshot_disk` (zero cycles); RAM lock is never held across disk I/O.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub(super) use super::snapshot_disk::retain_snapshot_jpeg;
pub use super::snapshot_disk::{
    CachedSnapshotFrame, MAX_DISK_BYTES, MAX_DISK_FILES, MAX_RAM_BYTES, MAX_RAM_ENTRIES,
    MAX_SNAPSHOT_JPEG_BYTES, SnapshotKey, SnapshotRecord, decode_snapshot_record,
    is_cacheable_snapshot_url, snapshot_clear_generation, write_pinned_to_disk_checked,
};
use super::snapshot_disk::{
    bump_clear_generation, clear_disk_dir, disk_stats_in, load_pinned_from_disk_in, record_matches,
    remove_origin_disk_entries, remove_pinned_disk_entry,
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
            // Prefer evicting disk-backed PinnedApp entries before RAM-only Tab entries.
            let pos = self
                .entries
                .iter()
                .position(|(k, _)| matches!(k, SnapshotKey::PinnedApp(_)))
                .unwrap_or(0);
            if let Some((_, evicted)) = self.entries.remove(pos) {
                self.ram_bytes = self.ram_bytes.saturating_sub(evicted.jpeg.len());
            }
        }
        self.ram_bytes = self.ram_bytes.saturating_add(need);
        self.entries.push_back((key, record));
        true
    }

    /// Inserts a snapshot for freeze BGRA eviction (`F1`): `PinnedApp` entries are backed by disk
    /// so always fit; RAM-only `Tab` entries evict only disk-backed `PinnedApp` entries and return
    /// `false` rather than stranding another frozen tab without a restorable snapshot.
    pub(super) fn put_for_freeze(&mut self, key: SnapshotKey, record: SnapshotRecord) -> bool {
        if matches!(key, SnapshotKey::PinnedApp(_)) {
            return self.put(key, record);
        }
        if record.jpeg.is_empty()
            || record.jpeg.len() > MAX_SNAPSHOT_JPEG_BYTES
            || !is_cacheable_snapshot_url(&record.url)
        {
            return false;
        }
        self.remove_ram_key(&key);
        let need = record.jpeg.len();
        while self.entries.len() >= MAX_RAM_ENTRIES || self.ram_bytes + need > MAX_RAM_BYTES {
            let Some(pos) = self
                .entries
                .iter()
                .position(|(k, _)| matches!(k, SnapshotKey::PinnedApp(_)))
            else {
                return false;
            };
            if let Some((_, evicted)) = self.entries.remove(pos) {
                self.ram_bytes = self.ram_bytes.saturating_sub(evicted.jpeg.len());
            }
        }
        self.ram_bytes = self.ram_bytes.saturating_add(need);
        self.entries.push_back((key, record));
        true
    }

    pub(super) fn remove_ram_key(&mut self, key: &SnapshotKey) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.ram_bytes = self.ram_bytes.saturating_sub(old.jpeg.len());
        }
    }

    pub(super) fn lookup_ram_only(
        &mut self,
        key: &SnapshotKey,
        expected_url_or_origin: &str,
        dark_mode: bool,
    ) -> Option<SnapshotRecord> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, rec) = self.entries.remove(pos)?;
        let matched = record_matches(&k, &rec, expected_url_or_origin, dark_mode);
        let out = matched.then(|| rec.clone());
        self.entries.push_back((k, rec));
        out
    }

    pub fn lookup(
        &mut self,
        key: &SnapshotKey,
        expected_url_or_origin: &str,
        dark_mode: bool,
    ) -> Option<SnapshotRecord> {
        if let Some(rec) = self.lookup_ram_only(key, expected_url_or_origin, dark_mode) {
            return Some(rec);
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
            .is_some_and(|dir| write_pinned_to_disk_checked(dir, app_id, record, None))
    }

    pub fn remove_key(&mut self, key: &SnapshotKey) {
        bump_clear_generation();
        self.remove_ram_key(key);
        if let (SnapshotKey::PinnedApp(app_id), Some(dir)) = (key, self.disk_dir.as_deref()) {
            remove_pinned_disk_entry(dir, app_id);
        }
    }

    pub fn remove_origin(&mut self, origin: &str) {
        bump_clear_generation();
        self.remove_ram_origin(origin);
        if let Some(dir) = self.disk_dir.as_deref() {
            remove_origin_disk_entries(dir, origin);
        }
    }

    fn remove_ram_origin(&mut self, origin: &str) {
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
    }

    pub fn clear_all(&mut self) {
        bump_clear_generation();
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

fn profile_root(profile_or_browser_dir: &Path) -> &Path {
    if profile_or_browser_dir.file_name().and_then(|n| n.to_str()) == Some("browser-profile") {
        profile_or_browser_dir
            .parent()
            .unwrap_or(profile_or_browser_dir)
    } else {
        profile_or_browser_dir
    }
}

pub(crate) fn shared_snapshot_cache(profile_dir: &Path) -> Arc<Mutex<BrowserSnapshotCache>> {
    let root = profile_root(profile_dir);
    let map = SNAPSHOT_CACHES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = g.get(root) {
        return Arc::clone(existing);
    }
    if g.len() >= 8
        && let Some(first) = g.keys().next().cloned()
    {
        g.remove(&first);
    }
    let dir = root.join("browser-snapshots");
    let cache = Arc::new(Mutex::new(BrowserSnapshotCache::new(Some(dir))));
    g.insert(root.to_path_buf(), Arc::clone(&cache));
    cache
}

/// Looks up a snapshot without holding the RAM mutex across disk I/O (prevents UI stalls).
pub(crate) fn lookup_shared_snapshot(
    profile_dir: &Path,
    key: &SnapshotKey,
    expected_url_or_origin: &str,
    dark_mode: bool,
) -> Option<SnapshotRecord> {
    let cache = shared_snapshot_cache(profile_dir);
    if let Some(rec) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup_ram_only(key, expected_url_or_origin, dark_mode)
    {
        return Some(rec);
    }
    let SnapshotKey::PinnedApp(app_id) = key else {
        return None;
    };
    let gen0 = snapshot_clear_generation();
    let dir = profile_root(profile_dir).join("browser-snapshots");
    let rec = load_pinned_from_disk_in(&dir, app_id, expected_url_or_origin, dark_mode)?;
    if snapshot_clear_generation() == gen0 {
        let _ = cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(key.clone(), rec.clone());
    }
    Some(rec)
}

pub(crate) fn evict_tab_ram_snapshot(profile_dir: &Path, tab_id: u64) {
    let Some(map) = SNAPSHOT_CACHES.get() else {
        return;
    };
    let root = profile_root(profile_dir);
    let cache = map
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .cloned();
    if let Some(cache) = cache {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove_ram_key(&SnapshotKey::Tab(tab_id));
    }
}

pub(crate) fn scrub_pinned_app_snapshot(profile_dir: &Path, app_id: &str) {
    bump_clear_generation();
    let root = profile_root(profile_dir);
    if let Some(map) = SNAPSHOT_CACHES.get()
        && let Some(cache) = map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(root)
            .cloned()
    {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove_ram_key(&SnapshotKey::PinnedApp(app_id.to_owned()));
    }
    remove_pinned_disk_entry(&root.join("browser-snapshots"), app_id);
}

/// Scrubs all cached snapshots for `origin` in RAM and directly on disk (even in a cold session
/// where `SNAPSHOT_CACHES` has never been initialized — `F5`).
pub fn scrub_origin_snapshots(origin: &str, profile_or_browser_dir: Option<&Path>) {
    bump_clear_generation();
    if let Some(map) = SNAPSHOT_CACHES.get() {
        let caches: Vec<_> = map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for cache in caches {
            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
            g.remove_ram_origin(origin);
            if let Some(dir) = g.disk_dir.as_deref() {
                remove_origin_disk_entries(dir, origin);
            }
        }
    }
    if let Some(dir) = profile_or_browser_dir {
        let root = profile_root(dir);
        remove_origin_disk_entries(&root.join("browser-snapshots"), origin);
        if root != dir {
            remove_origin_disk_entries(&dir.join("browser-snapshots"), origin);
        }
    }
}

pub(crate) fn scrub_profile_snapshots(browser_profile_dir: &Path) {
    bump_clear_generation();
    let root = profile_root(browser_profile_dir);
    if let Some(map) = SNAPSHOT_CACHES.get()
        && let Some(cache) = map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(root)
            .cloned()
    {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.entries.clear();
        g.ram_bytes = 0;
    }
    clear_disk_dir(&root.join("browser-snapshots"));
    if root != browser_profile_dir {
        clear_disk_dir(&browser_profile_dir.join("browser-snapshots"));
    }
}
