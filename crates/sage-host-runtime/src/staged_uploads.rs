//! Bounded staging registry for prompt image uploads.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sage_acp_protocol::intent::ImageMediaType;
use sage_host_protocol::rpc::HostRpcError;

const MAX_PENDING_UPLOADS: usize = 16;
const PENDING_UPLOAD_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_UPLOAD_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const MAX_UPLOAD_CHUNKS: u32 = 128;
const MAX_STAGED_READY: usize = 32;

struct PendingUpload {
    media_type: ImageMediaType,
    total_chunks: u32,
    chunks: Vec<Option<Vec<u8>>>,
    total_bytes: usize,
    updated_at: Instant,
}

struct StagedEntry {
    media_type: ImageMediaType,
    bytes: Vec<u8>,
    path: PathBuf,
}

pub(crate) struct StagedUploadRegistry {
    pending: HashMap<String, PendingUpload>,
    pending_ttl: Duration,
    ready_order: VecDeque<String>,
    ready: HashMap<String, StagedEntry>,
}

impl Default for StagedUploadRegistry {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
            pending_ttl: PENDING_UPLOAD_TTL,
            ready_order: VecDeque::new(),
            ready: HashMap::new(),
        }
    }
}

impl StagedUploadRegistry {
    pub(crate) fn set_pending_ttl(&mut self, ttl: Duration) {
        self.pending_ttl = ttl;
    }

    fn expire_stale_pending(&mut self, now: Instant) {
        let ttl = self.pending_ttl;
        self.pending
            .retain(|_, upload| now.saturating_duration_since(upload.updated_at) < ttl);
    }

    pub(crate) fn stage_chunk(
        &mut self,
        root: &Path,
        upload_id: String,
        chunk_index: u32,
        total_chunks: u32,
        media_type_str: &str,
        data: Vec<u8>,
    ) -> Result<bool, HostRpcError> {
        let now = Instant::now();
        self.expire_stale_pending(now);
        if !valid_upload_id(&upload_id) {
            return Err(HostRpcError::InvalidRequest {
                message: "invalid upload_id".into(),
            });
        }
        if total_chunks == 0 || total_chunks > MAX_UPLOAD_CHUNKS || chunk_index >= total_chunks {
            return Err(HostRpcError::InvalidRequest {
                message: "invalid attachment chunk index".into(),
            });
        }
        let media_type = parse_image_media_type(media_type_str)?;
        if !self.pending.contains_key(&upload_id)
            && self.pending.len() >= MAX_PENDING_UPLOADS
            && let Some(oldest_id) = self
                .pending
                .iter()
                .min_by_key(|(_, p)| p.updated_at)
                .map(|(k, _)| k.clone())
        {
            self.pending.remove(&oldest_id);
        }
        let entry = self
            .pending
            .entry(upload_id.clone())
            .or_insert_with(|| PendingUpload {
                media_type,
                total_chunks,
                chunks: vec![None; total_chunks as usize],
                total_bytes: 0,
                updated_at: now,
            });
        entry.updated_at = now;
        if entry.total_chunks != total_chunks || entry.media_type != media_type {
            self.pending.remove(&upload_id);
            return Err(HostRpcError::InvalidRequest {
                message: "inconsistent attachment chunk metadata".into(),
            });
        }
        let idx = chunk_index as usize;
        if let Some(prev) = &entry.chunks[idx] {
            entry.total_bytes = entry.total_bytes.saturating_sub(prev.len());
        }
        let next_total = entry.total_bytes.saturating_add(data.len());
        if next_total > MAX_UPLOAD_TOTAL_BYTES {
            self.pending.remove(&upload_id);
            return Err(HostRpcError::CapacityExceeded {
                message: "attachment exceeds 4 MiB upload limit".into(),
            });
        }
        entry.total_bytes = next_total;
        entry.chunks[idx] = Some(data);

        if entry.chunks.iter().any(Option::is_none) {
            return Ok(false);
        }
        let completed =
            self.pending
                .remove(&upload_id)
                .ok_or_else(|| HostRpcError::InvalidRequest {
                    message: "missing pending upload".into(),
                })?;
        let mut assembled = Vec::with_capacity(completed.total_bytes);
        for chunk in completed.chunks.into_iter().flatten() {
            assembled.extend_from_slice(&chunk);
        }
        if assembled.is_empty() {
            return Err(HostRpcError::InvalidRequest {
                message: "empty attachment upload".into(),
            });
        }
        let path = persist_staged_attachment(root, &upload_id, completed.media_type, &assembled)?;
        if let Some(prev) = self.ready.remove(&upload_id) {
            self.ready_order.retain(|queued| queued != &upload_id);
            if prev.path != path {
                let _ = std::fs::remove_file(&prev.path);
            }
        }
        while self.ready_order.len() >= MAX_STAGED_READY {
            if let Some(old_id) = self.ready_order.pop_front()
                && let Some(old) = self.ready.remove(&old_id)
            {
                let _ = std::fs::remove_file(&old.path);
            }
        }
        self.ready_order.push_back(upload_id.clone());
        self.ready.insert(
            upload_id,
            StagedEntry {
                media_type: completed.media_type,
                bytes: assembled,
                path,
            },
        );
        Ok(true)
    }

    pub(crate) fn take_staged(
        &mut self,
        ids: &[String],
    ) -> Result<Vec<(ImageMediaType, Vec<u8>)>, HostRpcError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id.as_str()) {
                return Err(HostRpcError::InvalidRequest {
                    message: format!("duplicate staged attachment id '{id}'"),
                });
            }
            if !self.ready.contains_key(id) {
                return Err(HostRpcError::NotFound {
                    message: format!("staged attachment '{id}' not found"),
                });
            }
        }
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = self.ready.remove(id) {
                self.ready_order.retain(|queued| queued != id);
                let _ = std::fs::remove_file(&entry.path);
                out.push((entry.media_type, entry.bytes));
            }
        }
        Ok(out)
    }
}

fn valid_upload_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn parse_image_media_type(raw: &str) -> Result<ImageMediaType, HostRpcError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image/png" => Ok(ImageMediaType::Png),
        "image/jpeg" | "image/jpg" => Ok(ImageMediaType::Jpeg),
        "image/webp" => Ok(ImageMediaType::Webp),
        _ => Err(HostRpcError::InvalidRequest {
            message: format!("unsupported prompt attachment media type '{raw}'"),
        }),
    }
}

fn persist_staged_attachment(
    root: &Path,
    upload_id: &str,
    media_type: ImageMediaType,
    bytes: &[u8],
) -> Result<PathBuf, HostRpcError> {
    std::fs::create_dir_all(root).map_err(|e| HostRpcError::InvalidRequest {
        message: format!("create staging dir failed: {e}"),
    })?;
    let ext = match media_type {
        ImageMediaType::Png => "png",
        ImageMediaType::Jpeg => "jpg",
        ImageMediaType::Webp => "webp",
    };
    let tmp = root.join(format!(".{upload_id}.{ext}.tmp"));
    let dst = root.join(format!("{upload_id}.{ext}"));
    std::fs::write(&tmp, bytes).map_err(|e| HostRpcError::InvalidRequest {
        message: format!("write staged attachment failed: {e}"),
    })?;
    std::fs::rename(&tmp, &dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        HostRpcError::InvalidRequest {
            message: format!("commit staged attachment failed: {e}"),
        }
    })?;
    Ok(dst)
}
