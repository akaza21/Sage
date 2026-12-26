//! Bounded in-RAM LRU snapshot cache and profile-scoped shared cache / scrub registry (`T1.2`).
//! Strictly one-way dependency on `snapshot_disk` (zero cycles); RAM lock is never held across disk I/O.

use sage_core::sync::lock;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

pub(super) use super::snapshot_disk::retain_snapshot_jpeg;
pub use super::snapshot_disk::{
    CachedSnapshotFrame, MAX_DISK_BYTES, MAX_DISK_FILES, MAX_RAM_BYTES, MAX_RAM_ENTRIES,
    MAX_SNAPSHOT_JPEG_BYTES, SnapshotKey, SnapshotRecord, decode_snapshot_record,
    is_cacheable_snapshot_url, snapshot_clear_generation, write_pinned_to_disk_checked,
};
use super::snapshot_disk::{
    bump_clear_generation, clear_disk_dir, disk_stats_in, is_cacheable_snapshot,
    load_pinned_from_disk_in, record_matches, remove_origin_disk_entries, remove_pinned_disk_entry,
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
        self.insert(key, record, true)
    }

    /// Inserts a snapshot for freeze BGRA eviction (`F1`): `PinnedApp` entries are backed by disk
    /// so always fit; RAM-only `Tab` entries evict only disk-backed `PinnedApp` entries and return
    /// `false` rather than stranding another frozen tab without a restorable snapshot.
    pub(super) fn put_for_freeze(&mut self, key: SnapshotKey, record: SnapshotRecord) -> bool {
        let may_evict_tabs = matches!(key, SnapshotKey::PinnedApp(_));
        self.insert(key, record, may_evict_tabs)
    }

    fn insert(&mut self, key: SnapshotKey, record: SnapshotRecord, may_evict_tabs: bool) -> bool {
        if !is_cacheable_snapshot(&record.url, &record.jpeg) {
            return false;
        }
        self.remove_ram_key(&key);
        let need = record.jpeg.len();
        while self.entries.len() >= MAX_RAM_ENTRIES || self.ram_bytes + need > MAX_RAM_BYTES {
            let on_disk = |(k, _): &(SnapshotKey, _)| matches!(k, SnapshotKey::PinnedApp(_));
            let oldest = self.entries.iter().position(on_disk);
            let Some(oldest) = oldest.or(may_evict_tabs.then_some(0)) else {
                return false;
            };
            self.remove_ram_entry(oldest);
        }
        self.ram_bytes += need;
        self.entries.push_back((key, record));
        true
    }

    fn remove_ram_entry(&mut self, index: usize) {
        if let Some((_, old)) = self.entries.remove(index) {
            self.ram_bytes = self.ram_bytes.saturating_sub(old.jpeg.len());
        }
    }

    pub(super) fn remove_ram_key(&mut self, key: &SnapshotKey) {
        if let Some(index) = self.entries.iter().position(|(k, _)| k == key) {
            self.remove_ram_entry(index);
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

    fn remove_ram_origin(&mut self, origin: &str) {
        self.entries.retain(|(_, rec)| rec.origin != origin);
        self.ram_bytes = self.entries.iter().map(|(_, rec)| rec.jpeg.len()).sum();
    }

    fn clear_ram(&mut self) {
        self.entries.clear();
        self.ram_bytes = 0;
    }

    pub fn clear_all(&mut self) {
        bump_clear_generation();
        self.clear_ram();
        if let Some(dir) = self.disk_dir.as_deref() {
            clear_disk_dir(dir);
        }
    }

    pub fn disk_stats(&self) -> (usize, usize) {
        self.disk_dir.as_deref().map_or((0, 0), disk_stats_in)
    }
}

type SharedCache = Arc<Mutex<BrowserSnapshotCache>>;

static SNAPSHOT_CACHES: LazyLock<Mutex<HashMap<PathBuf, SharedCache>>> =
    LazyLock::new(Default::default);

fn profile_root(profile_or_browser_dir: &Path) -> &Path {
    profile_or_browser_dir
        .parent()
        .filter(|_| profile_or_browser_dir.ends_with("browser-profile"))
        .unwrap_or(profile_or_browser_dir)
}

fn open_snapshot_cache(profile_dir: &Path) -> Option<SharedCache> {
    lock(&SNAPSHOT_CACHES)
        .get(profile_root(profile_dir))
        .cloned()
}

pub(super) fn snapshots_dir(profile_dir: &Path) -> PathBuf {
    profile_root(profile_dir).join("browser-snapshots")
}

fn snapshots_dirs(profile_or_browser_dir: &Path) -> [PathBuf; 2] {
    [
        snapshots_dir(profile_or_browser_dir),
        profile_or_browser_dir.join("browser-snapshots"),
    ]
}

pub(crate) fn shared_snapshot_cache(profile_dir: &Path) -> SharedCache {
    let root = profile_root(profile_dir);
    let mut g = lock(&SNAPSHOT_CACHES);
    if let Some(existing) = g.get(root) {
        return Arc::clone(existing);
    }
    if g.len() >= 8
        && let Some(first) = g.keys().next().cloned()
    {
        g.remove(&first);
    }
    let cache = BrowserSnapshotCache::new(Some(snapshots_dir(root)));
    let cache = Arc::new(Mutex::new(cache));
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
    if let Some(rec) = lock(&cache).lookup_ram_only(key, expected_url_or_origin, dark_mode) {
        return Some(rec);
    }
    let SnapshotKey::PinnedApp(app_id) = key else {
        return None;
    };
    let gen0 = snapshot_clear_generation();
    let dir = snapshots_dir(profile_dir);
    let rec = load_pinned_from_disk_in(&dir, app_id, expected_url_or_origin, dark_mode)?;
    if snapshot_clear_generation() == gen0 {
        let _ = lock(&cache).put(key.clone(), rec.clone());
    }
    Some(rec)
}

pub(crate) fn evict_tab_ram_snapshot(profile_dir: &Path, tab_id: u64) {
    if let Some(cache) = open_snapshot_cache(profile_dir) {
        lock(&cache).remove_ram_key(&SnapshotKey::Tab(tab_id));
    }
}

pub(crate) fn scrub_pinned_app_snapshot(profile_dir: &Path, app_id: &str) {
    bump_clear_generation();
    if let Some(cache) = open_snapshot_cache(profile_dir) {
        lock(&cache).remove_ram_key(&SnapshotKey::PinnedApp(app_id.to_owned()));
    }
    remove_pinned_disk_entry(&snapshots_dir(profile_dir), app_id);
}

/// Scrubs all cached snapshots for `origin` in RAM and directly on disk (even in a cold session
/// where no snapshot cache was opened — `F5`).
pub fn scrub_origin_snapshots(origin: &str, profile_or_browser_dir: Option<&Path>) {
    bump_clear_generation();
    let caches: Vec<_> = lock(&SNAPSHOT_CACHES).values().cloned().collect();
    for cache in caches {
        let mut g = lock(&cache);
        g.remove_ram_origin(origin);
        if let Some(dir) = g.disk_dir.as_deref() {
            remove_origin_disk_entries(dir, origin);
        }
    }
    for dir in profile_or_browser_dir.into_iter().flat_map(snapshots_dirs) {
        remove_origin_disk_entries(&dir, origin);
    }
}

pub(crate) fn scrub_profile_snapshots(browser_profile_dir: &Path) {
    bump_clear_generation();
    if let Some(cache) = open_snapshot_cache(browser_profile_dir) {
        lock(&cache).clear_ram();
    }
    for dir in snapshots_dirs(browser_profile_dir) {
        clear_disk_dir(&dir);
    }
}
