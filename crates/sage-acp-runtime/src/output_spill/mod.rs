use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sage_acp_core::OutputChunk;
use sage_acp_protocol::contract::SafeText;
use sage_acp_protocol::intent::SpillRef;
use sha2::{Digest, Sha256};

pub const MAX_SPILL_BLOB_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_SPILL_SESSION_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_SPILL_GLOBAL_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_SPILL_SLOTS: usize = 256;
pub const MAX_SLICE_BYTES: usize = 256 * 1024;
pub const DEFAULT_SLICE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpillLimits {
    pub max_blob_bytes: u64,
    pub max_session_bytes: u64,
    pub max_global_bytes: u64,
    pub max_slots: usize,
}

impl Default for SpillLimits {
    fn default() -> Self {
        Self {
            max_blob_bytes: MAX_SPILL_BLOB_BYTES,
            max_session_bytes: MAX_SPILL_SESSION_BYTES,
            max_global_bytes: MAX_SPILL_GLOBAL_BYTES,
            max_slots: MAX_SPILL_SLOTS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpillReadError {
    #[error("spill identifier or digest is invalid")]
    InvalidInput,
    #[error("full output is no longer available")]
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SpillKey {
    session_id: String,
    digest: String,
}

#[derive(Debug, Clone)]
struct SpillEntry {
    bytes: u64,
    path: PathBuf,
}

#[derive(Debug, Default)]
struct SpillIndex {
    order: VecDeque<SpillKey>,
    entries: HashMap<SpillKey, SpillEntry>,
    session_bytes: HashMap<String, u64>,
    global_bytes: u64,
}

impl SpillIndex {
    fn touch(&mut self, key: &SpillKey) {
        if let Some(pos) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }

    fn remove(&mut self, key: &SpillKey) -> Option<PathBuf> {
        let entry = self.entries.remove(key)?;
        if let Some(pos) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(pos);
        }
        self.global_bytes = self.global_bytes.saturating_sub(entry.bytes);
        if let Some(total) = self.session_bytes.get_mut(&key.session_id) {
            *total = total.saturating_sub(entry.bytes);
            if *total == 0 {
                self.session_bytes.remove(&key.session_id);
            }
        }
        Some(entry.path)
    }

    fn oldest_for_session(&self, session_id: &str) -> Option<SpillKey> {
        self.order
            .iter()
            .find(|key| key.session_id == session_id)
            .cloned()
    }
}

/// Disposable local-appdata cache of already-redacted tool output blobs.
/// Never stores durable truth or unredacted bytes; evicts LRU files on disk
/// and sweeps stale files from prior runs on startup.
#[derive(Debug)]
pub struct OutputSpillStore {
    root: PathBuf,
    limits: SpillLimits,
    index: Mutex<SpillIndex>,
}

impl OutputSpillStore {
    pub fn new(root: PathBuf) -> Self {
        Self::with_limits(root, SpillLimits::default())
    }

    pub fn with_limits(root: PathBuf, limits: SpillLimits) -> Self {
        Self {
            root,
            limits,
            index: Mutex::new(SpillIndex::default()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Removes stale spill files left behind by previous app sessions.
    pub fn sweep_stale(&self) {
        let mut index = self.lock_index();
        index.order.clear();
        index.entries.clear();
        index.session_bytes.clear();
        index.global_bytes = 0;
        drop(index);
        if self.root.exists() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// Persists already-redacted UTF-8 bytes under `<root>/<session_id>/<sha256>.bin`,
    /// enforcing per-blob, per-session, global, and LRU slot caps.
    pub fn write_redacted(&self, session_id: &str, redacted_bytes: &[u8]) -> io::Result<SpillRef> {
        if !is_safe_session_id(session_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid spill session id",
            ));
        }
        let effective_max_blob = self
            .limits
            .max_blob_bytes
            .min(self.limits.max_session_bytes)
            .min(self.limits.max_global_bytes);
        let max_blob = usize::try_from(effective_max_blob).unwrap_or(usize::MAX);
        let bounded = trim_utf8_prefix(redacted_bytes, max_blob);
        let digest = sha256_hex(bounded);
        let total_bytes = bounded.len() as u64;
        let lines = count_lines(bounded);
        let spill_ref = SpillRef {
            digest: SafeText::new("digest", digest.clone())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid digest"))?,
            total_bytes,
            lines,
        };
        let key = SpillKey {
            session_id: session_id.to_owned(),
            digest: digest.clone(),
        };
        let session_dir = self.root.join(session_id);
        let target_path = session_dir.join(format!("{digest}.bin"));

        let mut to_delete = Vec::new();
        {
            let mut index = self.lock_index();
            if index.entries.contains_key(&key) && target_path.is_file() {
                index.touch(&key);
                return Ok(spill_ref);
            }
            if let Some(old) = index.remove(&key) {
                to_delete.push(old);
            }
            while index.entries.len() >= self.limits.max_slots {
                let Some(oldest) = index.order.front().cloned() else {
                    break;
                };
                if let Some(path) = index.remove(&oldest) {
                    to_delete.push(path);
                }
            }
            while index
                .session_bytes
                .get(session_id)
                .copied()
                .unwrap_or(0)
                .saturating_add(total_bytes)
                > self.limits.max_session_bytes
            {
                let Some(oldest) = index.oldest_for_session(session_id) else {
                    break;
                };
                if let Some(path) = index.remove(&oldest) {
                    to_delete.push(path);
                }
            }
            while index.global_bytes.saturating_add(total_bytes) > self.limits.max_global_bytes {
                let Some(oldest) = index.order.front().cloned() else {
                    break;
                };
                if let Some(path) = index.remove(&oldest) {
                    to_delete.push(path);
                }
            }
        }
        remove_paths(&to_delete);

        fs::create_dir_all(&session_dir)?;
        let temp_path = session_dir.join(format!("{digest}.{}.tmp", uuid::Uuid::new_v4()));
        {
            let mut file = File::create(&temp_path)?;
            file.write_all(bounded)?;
            file.flush()?;
        }
        if let Err(error) = fs::rename(&temp_path, &target_path) {
            if target_path.exists() {
                let _ = fs::remove_file(&temp_path);
            } else {
                let _ = fs::remove_file(&temp_path);
                return Err(error);
            }
        }

        let mut index = self.lock_index();
        if !index.entries.contains_key(&key) {
            index.order.push_back(key.clone());
            index.entries.insert(
                key,
                SpillEntry {
                    bytes: total_bytes,
                    path: target_path,
                },
            );
            *index
                .session_bytes
                .entry(session_id.to_owned())
                .or_insert(0) += total_bytes;
            index.global_bytes = index.global_bytes.saturating_add(total_bytes);
        } else {
            index.touch(&key);
        }
        Ok(spill_ref)
    }

    /// Reads a bounded UTF-8 slice starting at byte `cursor` from a tracked spill blob.
    pub fn read_slice(
        &self,
        session_id: &str,
        digest: &str,
        cursor: u64,
        max_bytes: usize,
    ) -> Result<OutputChunk, SpillReadError> {
        if !is_safe_session_id(session_id)
            || !is_hex64(digest)
            || max_bytes == 0
            || max_bytes > MAX_SLICE_BYTES
        {
            return Err(SpillReadError::InvalidInput);
        }
        let key = SpillKey {
            session_id: session_id.to_owned(),
            digest: digest.to_owned(),
        };
        let (path, size) = {
            let mut index = self.lock_index();
            let Some(entry) = index.entries.get(&key).cloned() else {
                return Err(SpillReadError::Unavailable);
            };
            index.touch(&key);
            (entry.path, entry.bytes)
        };
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(_) => {
                let mut index = self.lock_index();
                let _ = index.remove(&key);
                return Err(SpillReadError::Unavailable);
            }
        };
        let actual_size = file.metadata().map(|m| m.len()).unwrap_or(size);
        let start = cursor.min(actual_size);
        if start >= actual_size {
            return Ok(OutputChunk {
                text: String::new(),
                start,
                next: start,
                dropped: 0,
                size: actual_size,
            });
        }
        file.seek(SeekFrom::Start(start))
            .map_err(|_| SpillReadError::Unavailable)?;
        let to_read = (actual_size - start).min(max_bytes as u64) as usize;
        let mut buf = vec![0u8; to_read];
        let mut read_total = 0;
        while read_total < to_read {
            match file.read(&mut buf[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(_) => return Err(SpillReadError::Unavailable),
            }
        }
        buf.truncate(read_total);
        let at_eof = start.saturating_add(read_total as u64) >= actual_size;
        let mut valid_len = if at_eof {
            buf.len()
        } else {
            trim_trailing_incomplete_utf8(&buf)
        };
        if valid_len == 0 && !buf.is_empty() {
            valid_len = buf.len();
        }
        let slice = &buf[..valid_len];
        let text = String::from_utf8_lossy(slice).into_owned();
        Ok(OutputChunk {
            text,
            start,
            next: start.saturating_add(valid_len as u64),
            dropped: 0,
            size: actual_size,
        })
    }

    pub fn evict_session(&self, session_id: &str) {
        if !is_safe_session_id(session_id) {
            return;
        }
        let mut to_delete = Vec::new();
        {
            let mut index = self.lock_index();
            let keys: Vec<SpillKey> = index
                .order
                .iter()
                .filter(|k| k.session_id == session_id)
                .cloned()
                .collect();
            for key in keys {
                if let Some(path) = index.remove(&key) {
                    to_delete.push(path);
                }
            }
        }
        remove_paths(&to_delete);
        let _ = fs::remove_dir(self.root.join(session_id));
    }

    fn lock_index(&self) -> std::sync::MutexGuard<'_, SpillIndex> {
        self.index
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn count_lines(bytes: &[u8]) -> u64 {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
    if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines + 1
    }
}

fn trim_utf8_prefix(bytes: &[u8], max_bytes: usize) -> &[u8] {
    if bytes.len() <= max_bytes {
        return bytes;
    }
    let end = trim_trailing_incomplete_utf8(&bytes[..max_bytes]);
    &bytes[..end]
}

fn trim_trailing_incomplete_utf8(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let mut start = bytes.len() - 1;
    let floor = bytes.len().saturating_sub(4);
    while start > floor && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start -= 1;
    }
    match std::str::from_utf8(&bytes[start..]) {
        Ok(_) => bytes.len(),
        Err(err) if err.error_len().is_none() => start + err.valid_up_to(),
        Err(_) => bytes.len(),
    }
}

fn remove_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests;
