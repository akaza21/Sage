//! Shared persisted binary-identity key (`canonical_path + byte_len + modified_ms`),
//! epoch clock, and atomic JSON write helper reused by `DisplayVersionCache` and
//! Antigravity's persisted models cache (`T5`, Rule 7).

use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// Persisted failure backoff window shared by version and model probes (1 hour).
pub const BINARY_PROBE_FAILURE_BACKOFF_MS: u64 = 60 * 60 * 1000;

/// Stable on-disk binary identity (`canonical_path + byte_len + modified_ms`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BinaryFileIdentity {
    pub canonical_path: String,
    pub byte_len: u64,
    pub modified_ms: u64,
}

/// Current wall-clock timestamp in epoch milliseconds.
pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
}

/// Computes the canonical file identity (`path + size + mtime`) for an installed binary. A package
/// manager's `.cmd` launcher stays the same through an update, so what it starts counts instead.
pub fn read_binary_identity(path: &Path) -> Option<BinaryFileIdentity> {
    let canonical = super::shim_target(path).or_else(|| path.canonicalize().ok())?;
    let metadata = fs::metadata(&canonical).ok()?;
    let modified_ms = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    Some(BinaryFileIdentity {
        canonical_path: canonical.to_string_lossy().into_owned(),
        byte_len: metadata.len(),
        modified_ms,
    })
}

/// Atomically writes `json` to `path` via a PID-unique temp file with Windows rename fallback.
pub fn write_json_atomic(path: &Path, json: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if fs::write(&tmp, json).is_ok() {
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(path);
            let _ = fs::rename(&tmp, path);
        }
        let _ = fs::remove_file(&tmp);
    }
}
