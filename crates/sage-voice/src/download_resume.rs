//! Validator-checked HTTP resume sidecars and verified-file warm-cache receipts (#1441).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::manifest::verify_file_digest;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ResumeMeta {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub expected_sha256: String,
    pub expected_bytes: u64,
    pub offset: u64,
}

impl ResumeMeta {
    /// Returns a strong `ETag` or `Last-Modified` validator suitable for `If-Range`.
    pub(crate) fn if_range_validator(&self) -> Option<&str> {
        if let Some(etag) = self.etag.as_deref()
            && !etag.trim().is_empty()
            && !etag.trim_start().starts_with("W/")
        {
            return Some(etag.trim());
        }
        self.last_modified
            .as_deref()
            .map(str::trim)
            .filter(|val| !val.is_empty())
    }

    pub(crate) fn matches_part(
        &self,
        expected_sha256: &str,
        expected_bytes: u64,
        offset: u64,
    ) -> bool {
        self.expected_sha256.eq_ignore_ascii_case(expected_sha256)
            && self.expected_bytes == expected_bytes
            && self.offset == offset
    }
}

pub(crate) fn resume_meta_path(part_path: &Path) -> PathBuf {
    let mut name = part_path.as_os_str().to_os_string();
    name.push(".meta");
    PathBuf::from(name)
}

pub(crate) fn read_resume_meta(part_path: &Path) -> Option<ResumeMeta> {
    let bytes = fs::read(resume_meta_path(part_path)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn write_resume_meta(part_path: &Path, meta: &ResumeMeta) {
    if let Ok(bytes) = serde_json::to_vec(meta) {
        let _ = fs::write(resume_meta_path(part_path), bytes);
    }
}

pub(crate) fn remove_part_and_meta(part_path: &Path) {
    let _ = fs::remove_file(part_path);
    let _ = fs::remove_file(resume_meta_path(part_path));
}

pub(crate) fn validator_changed(
    prev: &ResumeMeta,
    resp_etag: Option<&str>,
    resp_last_modified: Option<&str>,
) -> bool {
    if let (Some(old), Some(new)) = (prev.etag.as_deref(), resp_etag)
        && old.trim() != new.trim()
    {
        return true;
    }
    if let (Some(old), Some(new)) = (prev.last_modified.as_deref(), resp_last_modified)
        && old.trim() != new.trim()
    {
        return true;
    }
    false
}

/// Validates an HTTP 206 `Content-Range: bytes <start>-<end>/<total|*>` header
/// against the exact requested `[expected_start, expected_end]` byte window.
pub(crate) fn validate_content_range(
    header: Option<&str>,
    expected_start: u64,
    expected_end: u64,
) -> Result<(), String> {
    let raw = header
        .map(str::trim)
        .ok_or_else(|| "Partial download response missing Content-Range header.".to_owned())?;
    let spec = raw
        .strip_prefix("bytes ")
        .ok_or_else(|| format!("Unsupported Content-Range unit: {raw}"))?;
    let (range_part, total_part) = spec
        .split_once('/')
        .ok_or_else(|| format!("Malformed Content-Range header: {raw}"))?;
    let (start_s, end_s) = range_part
        .split_once('-')
        .ok_or_else(|| format!("Malformed Content-Range span: {raw}"))?;
    let start: u64 = start_s
        .parse()
        .map_err(|_| format!("Invalid Content-Range start: {raw}"))?;
    let end: u64 = end_s
        .parse()
        .map_err(|_| format!("Invalid Content-Range end: {raw}"))?;
    if start != expected_start || end != expected_end || start > end {
        return Err(format!(
            "Content-Range mismatch: expected bytes {expected_start}-{expected_end}, got {raw}"
        ));
    }
    if total_part != "*" {
        let total: u64 = total_part
            .parse()
            .map_err(|_| format!("Invalid Content-Range total: {raw}"))?;
        if end >= total {
            return Err(format!("Content-Range end exceeds total length: {raw}"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct VerifiedReceipt {
    sha256: String,
    bytes: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
}

fn receipt_path(root: &Path, filename: &str, expected_sha256: &str) -> PathBuf {
    let tag: String = expected_sha256.chars().take(16).collect();
    root.join("receipts")
        .join(format!("{filename}.{tag}.verified.json"))
}

fn file_stamp(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

/// Returns `true` if `final_path` is present and verified against `expected_bytes` and
/// `expected_sha256` (fast-pathing via mtime/size receipt, falling back to full SHA-256).
pub(crate) fn is_verified_cached_file(
    root: &Path,
    final_path: &Path,
    filename: &str,
    expected_bytes: u64,
    expected_sha256: &str,
) -> bool {
    let Some((len, mtime_secs, mtime_nanos)) = file_stamp(final_path) else {
        return false;
    };
    if len != expected_bytes {
        return false;
    }
    let rpath = receipt_path(root, filename, expected_sha256);
    if let Ok(bytes) = fs::read(&rpath)
        && let Ok(receipt) = serde_json::from_slice::<VerifiedReceipt>(&bytes)
        && receipt.sha256.eq_ignore_ascii_case(expected_sha256)
        && receipt.bytes == expected_bytes
        && receipt.mtime_secs == mtime_secs
        && receipt.mtime_nanos == mtime_nanos
    {
        return true;
    }
    if verify_file_digest(final_path, expected_bytes, expected_sha256).is_ok() {
        write_verified_receipt(root, final_path, filename, expected_bytes, expected_sha256);
        return true;
    }
    let _ = fs::remove_file(&rpath);
    false
}

pub(crate) fn write_verified_receipt(
    root: &Path,
    final_path: &Path,
    filename: &str,
    expected_bytes: u64,
    expected_sha256: &str,
) {
    let Some((len, mtime_secs, mtime_nanos)) = file_stamp(final_path) else {
        return;
    };
    if len != expected_bytes {
        return;
    }
    let dir = root.join("receipts");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let receipt = VerifiedReceipt {
        sha256: expected_sha256.to_ascii_lowercase(),
        bytes: expected_bytes,
        mtime_secs,
        mtime_nanos,
    };
    if let Ok(bytes) = serde_json::to_vec(&receipt) {
        let _ = fs::write(receipt_path(root, filename, expected_sha256), bytes);
    }
}
