//! Persistent bounded content-hash -> filename store for user-attached images
//! (`<profile_dir>/attachment-names.json`, max 512 entries, atomic write) plus
//! per-pane render cache avoiding repeat base64 decoding or hashing on the UI thread.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;

pub const MAX_REMEMBERED_IMAGE_NAMES: usize = 512;
const MAX_PANE_ATTACHMENT_NAME_CACHE: usize = 256;
const ATTACHMENT_NAMES_FILE: &str = "attachment-names.json";

static TMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

fn content_hash_hex(bytes: &[u8]) -> String {
    // 128-bit FNV-1a: fast, deterministic, zero extra dependencies, negligible collision risk.
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("{hash:032x}")
}

/// Bounded LRU/FIFO store mapping image content hashes to original user filenames.
#[derive(Debug, Default, Clone)]
pub struct AttachmentNameStore {
    entries: VecDeque<(String, String)>,
}

impl AttachmentNameStore {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(pairs) = serde_json::from_str::<Vec<[String; 2]>>(&raw) else {
            return Self::default();
        };
        let mut entries = VecDeque::with_capacity(pairs.len().min(MAX_REMEMBERED_IMAGE_NAMES));
        for [hash, label] in pairs {
            let clean = label.trim();
            if hash.is_empty() || clean.is_empty() {
                continue;
            }
            if let Some(pos) = entries.iter().position(|(k, _)| k == &hash) {
                entries.remove(pos);
            }
            if entries.len() >= MAX_REMEMBERED_IMAGE_NAMES {
                entries.pop_front();
            }
            entries.push_back((hash, clean.to_owned()));
        }
        Self { entries }
    }

    pub fn save(&self, path: &Path) {
        let pairs: Vec<[&str; 2]> = self
            .entries
            .iter()
            .map(|(k, v)| [k.as_str(), v.as_str()])
            .collect();
        let Ok(json) = serde_json::to_vec(&pairs) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let seq = TMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            "{}.{}.{seq}.tmp",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(ATTACHMENT_NAMES_FILE),
            std::process::id()
        );
        let tmp_path = path.with_file_name(tmp_name);
        if std::fs::write(&tmp_path, &json).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return;
        }
        if std::fs::rename(&tmp_path, path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    }

    pub fn remember(&mut self, bytes: &[u8], label: &str) -> bool {
        let clean = label.trim();
        if bytes.is_empty() || clean.is_empty() {
            return false;
        }
        let key = content_hash_hex(bytes);
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= MAX_REMEMBERED_IMAGE_NAMES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, clean.to_owned()));
        true
    }

    pub fn lookup(&self, bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() {
            return None;
        }
        let key = content_hash_hex(bytes);
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == &key)
            .map(|(_, name)| name.clone())
    }

    pub fn lookup_data_url(&self, data_url: &str) -> Option<String> {
        let (_, b64) = data_url.split_once(";base64,")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        self.lookup(&bytes)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Per-pane bounded cache mapping `(item_id, image_index, data_url_len)` to resolved display names
/// so `render_turn` never re-decodes base64 or re-hashes image bytes across render frames.
#[derive(Debug, Default)]
pub struct AttachmentNameCache {
    map: HashMap<(String, usize, usize), Option<String>>,
    order: VecDeque<(String, usize, usize)>,
}

impl AttachmentNameCache {
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn resolve_or_insert<F>(
        &mut self,
        item_id: &str,
        image_index: usize,
        data_url_len: usize,
        resolve: F,
    ) -> Option<String>
    where
        F: FnOnce() -> Option<String>,
    {
        let key = (item_id.to_owned(), image_index, data_url_len);
        if let Some(hit) = self.map.get(&key) {
            return hit.clone();
        }
        let resolved = resolve();
        while self.map.len() >= MAX_PANE_ATTACHMENT_NAME_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
        self.map.insert(key.clone(), resolved.clone());
        self.order.push_back(key);
        resolved
    }
}

fn default_store_path() -> PathBuf {
    crate::runtime::resolve_profile_dir().join(ATTACHMENT_NAMES_FILE)
}

fn global_store() -> &'static Mutex<AttachmentNameStore> {
    static STORE: OnceLock<Mutex<AttachmentNameStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(AttachmentNameStore::load(&default_store_path())))
}

/// Records the original filename for a user-attached image and persists the bounded registry to
/// `<profile_dir>/attachment-names.json` so sent message bubbles survive app restarts.
pub(in crate::agent) fn remember_attached_image_name(bytes: &[u8], label: &str) {
    let snapshot = {
        let Ok(mut guard) = global_store().lock() else {
            return;
        };
        if !guard.remember(bytes, label) {
            return;
        }
        guard.clone()
    };
    snapshot.save(&default_store_path());
}

/// Looks up a previously remembered filename for raw image bytes.
pub(in crate::agent) fn lookup_attached_image_name(bytes: &[u8]) -> Option<String> {
    let guard = global_store().lock().ok()?;
    guard.lookup(bytes)
}

/// Looks up a previously remembered filename for a `data:image/...;base64,...` URL.
pub(in crate::agent) fn lookup_attached_image_name_for_data_url(data_url: &str) -> Option<String> {
    let (_, b64) = data_url.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    lookup_attached_image_name(&bytes)
}
