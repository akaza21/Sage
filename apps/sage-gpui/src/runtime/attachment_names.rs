//! Persistent bounded content-hash -> filename store for user-attached images
//! (`<profile_dir>/attachment-names.json`, max 512 entries, atomic write).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;

pub const MAX_REMEMBERED_IMAGE_NAMES: usize = 512;
const ATTACHMENT_NAMES_FILE: &str = "attachment-names.json";

static TMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) fn content_hash_hex(bytes: &[u8]) -> String {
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

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The filenames of images attached in one profile, read from
/// `<profile_dir>/attachment-names.json` at the first use.
#[derive(Default)]
pub(super) struct ProfileAttachmentNames(OnceLock<Mutex<AttachmentNameStore>>);

impl super::BackendRuntime {
    fn attachment_names_path(&self) -> PathBuf {
        self.inner.profile_dir.join(ATTACHMENT_NAMES_FILE)
    }

    fn attachment_names(&self) -> &Mutex<AttachmentNameStore> {
        (self.inner.attachment_names.0)
            .get_or_init(|| Mutex::new(AttachmentNameStore::load(&self.attachment_names_path())))
    }

    /// Records the original filename for a user-attached image, so sent message bubbles survive
    /// app restarts.
    pub(crate) fn remember_attached_image_name(&self, bytes: &[u8], label: &str) {
        let snapshot = {
            let Ok(mut guard) = self.attachment_names().lock() else {
                return;
            };
            if !guard.remember(bytes, label) {
                return;
            }
            guard.clone()
        };
        snapshot.save(&self.attachment_names_path());
    }

    /// Looks up a previously remembered filename for raw image bytes.
    pub(crate) fn attached_image_name(&self, bytes: &[u8]) -> Option<String> {
        self.attachment_names().lock().ok()?.lookup(bytes)
    }

    /// Looks up a previously remembered filename for a `data:image/...;base64,...` URL.
    pub(crate) fn attached_image_name_for_data_url(&self, data_url: &str) -> Option<String> {
        let (_, b64) = data_url.split_once(";base64,")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        self.attached_image_name(&bytes)
    }
}
