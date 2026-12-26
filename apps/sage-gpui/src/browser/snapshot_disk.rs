//! Snapshot types, bounds, URL privacy/matching rules, and serialized symlink-safe `0o600` disk
//! cache (`<profile_dir>/browser-snapshots/<sha256-hex(app_id)>.jpg` + bounded `index.json`).
//! Leaf module: depends only on `fetch` and `omnibox_rules` (zero cycles).

use sage_core::sync::lock;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};
use sage_workbench_store::{content_sha256_hex, is_sensitive_origin};
use serde_json::{Value, json};
use url::Url;

use super::fetch::validate_and_normalize_url;
use super::omnibox_rules::origin_of_url;
use super::profile::create_private_dir;

pub const MAX_SNAPSHOT_JPEG_BYTES: usize = 256 * 1024;
pub const MAX_RAM_ENTRIES: usize = 8;
pub const MAX_RAM_BYTES: usize = 1_536 * 1024;
pub const MAX_DISK_FILES: usize = 16;
pub const MAX_DISK_BYTES: usize = 4 * 1024 * 1024;

static DISK_LOCK: Mutex<()> = Mutex::new(());
static CLEAR_GEN: AtomicU64 = AtomicU64::new(1);

pub fn snapshot_clear_generation() -> u64 {
    CLEAR_GEN.load(Ordering::Acquire)
}

pub(super) fn bump_clear_generation() -> u64 {
    CLEAR_GEN.fetch_add(1, Ordering::AcqRel) + 1
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SnapshotKey {
    PinnedApp(String),
    Tab(u64),
}

#[derive(Debug, Clone)]
pub struct SnapshotRecord {
    pub jpeg: Arc<[u8]>,
    pub url: String,
    pub origin: String,
    pub dark_mode: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub draw_width: f32,
    pub draw_height: f32,
    pub edge_bg: Option<gpui::Rgba>,
    pub updated_at_ms: i64,
}

#[derive(Clone)]
pub struct CachedSnapshotFrame {
    pub image: Arc<RenderImage>,
    pub draw_width: f32,
    pub draw_height: f32,
    pub edge_bg: Option<gpui::Rgba>,
    pub url: String,
    pub dark_mode: bool,
}

pub fn is_cacheable_snapshot_url(url: &str) -> bool {
    let Ok(p) = Url::parse(url) else { return false };
    matches!(p.scheme(), "http" | "https")
        && p.origin().ascii_serialization() != "null"
        && p.host_str()
            .is_some_and(|h| !h.is_empty() && !is_sensitive_origin(h))
}

pub(super) fn retain_snapshot_jpeg(
    url: &str,
    is_error_page: bool,
    bytes: &[u8],
) -> Option<Arc<[u8]>> {
    (!is_error_page && is_cacheable_snapshot(url, bytes)).then(|| Arc::from(bytes))
}

pub(super) fn is_cacheable_snapshot(url: &str, jpeg: &[u8]) -> bool {
    !jpeg.is_empty() && jpeg.len() <= MAX_SNAPSHOT_JPEG_BYTES && is_cacheable_snapshot_url(url)
}

pub fn decode_snapshot_record(
    rec: &SnapshotRecord,
    svg: &SvgRenderer,
) -> Option<CachedSnapshotFrame> {
    let image = Image::from_bytes(ImageFormat::Jpeg, rec.jpeg.to_vec())
        .to_image_data(svg.clone())
        .ok()?;
    Some(CachedSnapshotFrame {
        image,
        draw_width: rec.draw_width.max(1.0),
        draw_height: rec.draw_height.max(1.0),
        edge_bg: rec.edge_bg,
        url: rec.url.clone(),
        dark_mode: rec.dark_mode,
    })
}

fn strip_fragment_url(raw: &str) -> Option<String> {
    let mut parsed = validate_and_normalize_url(raw).ok()?;
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

pub(super) fn record_matches(
    key: &SnapshotKey,
    rec: &SnapshotRecord,
    expected_url_or_origin: &str,
    dark_mode: bool,
) -> bool {
    if rec.dark_mode != dark_mode || !is_cacheable_snapshot_url(&rec.url) {
        return false;
    }
    match key {
        SnapshotKey::PinnedApp(_) => {
            let expected = origin_of_url(expected_url_or_origin)
                .unwrap_or_else(|| expected_url_or_origin.trim().to_owned());
            !expected.is_empty() && rec.origin == expected
        }
        SnapshotKey::Tab(_) => {
            let expected = strip_fragment_url(expected_url_or_origin);
            expected.is_some() && strip_fragment_url(&rec.url) == expected
        }
    }
}

fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        meta.file_type().is_symlink() || (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn remove_unless_link(path: &Path) {
    if !is_symlink_or_reparse(path) {
        let _ = fs::remove_file(path);
    }
}

fn ensure_safe_dir(dir: &Path) -> bool {
    !is_symlink_or_reparse(dir) && (dir.is_dir() || create_private_dir(dir).is_ok())
}

fn write_file_restricted(dir: &Path, name: &str, data: &[u8]) -> bool {
    let dest = dir.join(name);
    if !ensure_safe_dir(dir) || is_symlink_or_reparse(&dest) {
        return false;
    }
    let tmp = dir.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let ok = opts.open(&tmp).and_then(|mut f| f.write_all(data)).is_ok()
        && (fs::rename(&tmp, &dest).is_ok()
            || (!is_symlink_or_reparse(&dest)
                && fs::remove_file(&dest).is_ok()
                && fs::rename(&tmp, &dest).is_ok()));
    if !ok {
        let _ = fs::remove_file(&tmp);
    }
    ok
}

fn disk_file_name(app_id: &str) -> String {
    format!("{}.jpg", content_sha256_hex(app_id.as_bytes()))
}

struct DiskEntry {
    app_id: String,
    file: String,
    bytes: usize,
    snapshot: SnapshotRecord,
}

fn read_disk_index(dir: &Path) -> Vec<DiskEntry> {
    let path = dir.join("index.json");
    if is_symlink_or_reparse(dir) || is_symlink_or_reparse(&path) {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<Value>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let text = |key: &str| v[key].as_str().map(str::to_owned);
            let number = |key: &str| v[key].as_f64().map(|n| n as f32);
            let edge_bg = v["edgeBg"].as_array().filter(|a| a.len() == 4).map(|a| {
                let channel = |i: usize, missing: f64| a[i].as_f64().unwrap_or(missing) as f32;
                gpui::Rgba {
                    r: channel(0, 0.0),
                    g: channel(1, 0.0),
                    b: channel(2, 0.0),
                    a: channel(3, 1.0),
                }
            });
            Some(DiskEntry {
                app_id: text("appId")?,
                file: text("file")?,
                bytes: v["bytes"].as_u64()? as usize,
                snapshot: SnapshotRecord {
                    jpeg: Arc::default(),
                    url: text("url")?,
                    origin: text("origin")?,
                    dark_mode: v["darkMode"].as_bool()?,
                    viewport_width: v["vw"].as_u64()? as u32,
                    viewport_height: v["vh"].as_u64()? as u32,
                    draw_width: number("dw")?,
                    draw_height: number("dh")?,
                    edge_bg,
                    updated_at_ms: v["updatedAtMs"].as_i64()?,
                },
            })
        })
        .collect()
}

fn write_disk_index(dir: &Path, entries: &[DiskEntry]) -> bool {
    let arr: Vec<Value> = entries
        .iter()
        .map(|e| {
            let s = &e.snapshot;
            json!({
                "appId": e.app_id, "file": e.file, "url": s.url, "origin": s.origin,
                "darkMode": s.dark_mode, "vw": s.viewport_width, "vh": s.viewport_height,
                "dw": s.draw_width, "dh": s.draw_height,
                "edgeBg": s.edge_bg.map(|c| [c.r, c.g, c.b, c.a]),
                "bytes": e.bytes, "updatedAtMs": s.updated_at_ms,
            })
        })
        .collect();
    serde_json::to_vec(&Value::Array(arr))
        .ok()
        .is_some_and(|bytes| write_file_restricted(dir, "index.json", &bytes))
}

pub(super) fn disk_stats_in(dir: &Path) -> (usize, usize) {
    let _g = lock(&DISK_LOCK);
    let entries = read_disk_index(dir);
    (entries.len(), entries.iter().map(|e| e.bytes).sum())
}

pub fn write_pinned_to_disk_checked(
    dir: &Path,
    app_id: &str,
    rec: &SnapshotRecord,
    expected_gen: Option<u64>,
) -> bool {
    if !is_cacheable_snapshot(&rec.url, &rec.jpeg) {
        return false;
    }
    let _g = lock(&DISK_LOCK);
    if expected_gen.is_some_and(|g| CLEAR_GEN.load(Ordering::Acquire) != g) {
        return false;
    }
    let file = disk_file_name(app_id);
    if !write_file_restricted(dir, &file, &rec.jpeg) {
        return false;
    }
    if expected_gen.is_some_and(|g| CLEAR_GEN.load(Ordering::Acquire) != g) {
        remove_unless_link(&dir.join(&file));
        return false;
    }
    let mut entries = read_disk_index(dir);
    entries.retain(|e| e.app_id != app_id);
    entries.push(DiskEntry {
        app_id: app_id.to_owned(),
        file,
        bytes: rec.jpeg.len(),
        snapshot: rec.clone(),
    });
    entries.sort_by_key(|e| e.snapshot.updated_at_ms);
    let mut total: usize = entries.iter().map(|e| e.bytes).sum();
    while entries.len() > MAX_DISK_FILES || total > MAX_DISK_BYTES {
        let old = entries.remove(0);
        total = total.saturating_sub(old.bytes);
        remove_unless_link(&dir.join(&old.file));
    }
    write_disk_index(dir, &entries)
}

pub(super) fn load_pinned_from_disk_in(
    dir: &Path,
    app_id: &str,
    expected_url_or_origin: &str,
    dark_mode: bool,
) -> Option<SnapshotRecord> {
    let _g = lock(&DISK_LOCK);
    if is_symlink_or_reparse(dir) {
        return None;
    }
    let entry = read_disk_index(dir)
        .into_iter()
        .find(|e| e.app_id == app_id)?;
    let path = dir.join(&entry.file);
    if is_symlink_or_reparse(&path) {
        return None;
    }
    let meta = fs::metadata(&path).ok()?;
    if meta.len() == 0 || meta.len() as usize > MAX_SNAPSHOT_JPEG_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let rec = SnapshotRecord {
        jpeg: Arc::from(bytes),
        ..entry.snapshot
    };
    record_matches(
        &SnapshotKey::PinnedApp(app_id.to_owned()),
        &rec,
        expected_url_or_origin,
        dark_mode,
    )
    .then_some(rec)
}

fn remove_disk_entries(dir: &Path, pred: impl Fn(&DiskEntry) -> bool, direct: Option<String>) {
    let _g = lock(&DISK_LOCK);
    if is_symlink_or_reparse(dir) || !dir.is_dir() {
        return;
    }
    let mut entries = read_disk_index(dir);
    let removed: Vec<_> = entries.extract_if(.., |e| pred(e)).collect();
    for name in removed.iter().map(|e| &e.file).chain(&direct) {
        remove_unless_link(&dir.join(name));
    }
    if !removed.is_empty() {
        let _ = write_disk_index(dir, &entries);
    }
}

pub(super) fn remove_pinned_disk_entry(dir: &Path, app_id: &str) {
    remove_disk_entries(dir, |e| e.app_id == app_id, Some(disk_file_name(app_id)));
}

pub(super) fn remove_origin_disk_entries(dir: &Path, origin: &str) {
    remove_disk_entries(dir, |e| e.snapshot.origin == origin, None);
}

pub(super) fn clear_disk_dir(dir: &Path) {
    let _g = lock(&DISK_LOCK);
    if is_symlink_or_reparse(dir) || !dir.is_dir() {
        return;
    }
    if let Ok(read) = fs::read_dir(dir) {
        for entry in read.flatten().take(64) {
            let p = entry.path();
            if p.is_file() {
                remove_unless_link(&p);
            }
        }
    }
}
