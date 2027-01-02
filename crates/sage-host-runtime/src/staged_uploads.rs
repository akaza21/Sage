//! Client-scoped, bounded staging registry for prompt image uploads (`#1416`).
//!
//! Supports negotiated 512 KiB (`REMOTE_STAGE_CHUNK_BYTES`) concurrent/out-of-order
//! chunked uploads as well as legacy 48 KiB serial uploads, enforces strict
//! per-client ownership and TTL/disconnect reclamation, and preserves the 4 MiB
//! stored image limit.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sage_acp_protocol::intent::ImageMediaType;
use sage_core::limits::{REMOTE_STAGE_CHUNK_BYTES, STORED_IMAGE_BYTES};
use sage_host_protocol::rpc::HostRpcError;

const MAX_PENDING_UPLOADS: usize = 16;
const PENDING_UPLOAD_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_UPLOAD_TOTAL_BYTES: usize = STORED_IMAGE_BYTES;
const MAX_PENDING_TOTAL_BYTES: usize = 4 * STORED_IMAGE_BYTES;
const MAX_UPLOAD_CHUNKS: u32 = 128;
const MAX_STAGED_READY: usize = 32;

struct PendingUpload {
    owner_client_id: String,
    media_type: ImageMediaType,
    total_chunks: u32,
    chunks: Vec<Option<Vec<u8>>>,
    total_bytes: usize,
    updated_at: Instant,
}

struct StagedEntry {
    owner_client_id: String,
    media_type: ImageMediaType,
    bytes: Vec<u8>,
    path: PathBuf,
    staged_at: Instant,
}

pub(crate) struct StagedUploadRegistry {
    pending: HashMap<String, PendingUpload>,
    pending_total_bytes: usize,
    pending_ttl: Duration,
    ready_order: VecDeque<String>,
    ready: HashMap<String, StagedEntry>,
}

impl Default for StagedUploadRegistry {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
            pending_total_bytes: 0,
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

    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.pending.len(), self.ready.len())
    }

    pub(crate) fn expire_stale(&mut self, now: Instant) {
        let ttl = self.pending_ttl;
        let expired_pending: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, upload)| now.saturating_duration_since(upload.updated_at) >= ttl)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_pending {
            self.remove_pending(&id);
        }
        let ready_ttl = ttl.max(PENDING_UPLOAD_TTL);
        let expired_ready: Vec<String> = self
            .ready
            .iter()
            .filter(|(_, entry)| now.saturating_duration_since(entry.staged_at) >= ready_ttl)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired_ready {
            self.remove_ready(&id);
        }
    }

    pub(crate) fn forget_client(&mut self, client_id: &str) {
        let pending_ids: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, up)| up.owner_client_id == client_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in pending_ids {
            self.remove_pending(&id);
        }
        let ready_ids: Vec<String> = self
            .ready
            .iter()
            .filter(|(_, entry)| entry.owner_client_id == client_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ready_ids {
            self.remove_ready(&id);
        }
    }

    pub(crate) fn clear_all(&mut self) {
        self.pending.clear();
        self.pending_total_bytes = 0;
        self.ready_order.clear();
        for (_, entry) in self.ready.drain() {
            let _ = std::fs::remove_file(&entry.path);
        }
    }

    fn remove_pending(&mut self, upload_id: &str) -> Option<PendingUpload> {
        let removed = self.pending.remove(upload_id)?;
        self.pending_total_bytes = self.pending_total_bytes.saturating_sub(removed.total_bytes);
        Some(removed)
    }

    fn remove_ready(&mut self, upload_id: &str) -> Option<StagedEntry> {
        let removed = self.ready.remove(upload_id)?;
        self.ready_order.retain(|queued| queued != upload_id);
        let _ = std::fs::remove_file(&removed.path);
        Some(removed)
    }

    fn evict_oldest_pending_except(&mut self, keep_id: &str) -> bool {
        let Some(oldest_id) = self
            .pending
            .iter()
            .filter(|(k, _)| k.as_str() != keep_id)
            .min_by_key(|(_, p)| p.updated_at)
            .map(|(k, _)| k.clone())
        else {
            return false;
        };
        self.remove_pending(&oldest_id);
        true
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "protocol chunk staging parameters"
    )]
    pub(crate) fn stage_chunk(
        &mut self,
        root: &Path,
        client_id: &str,
        upload_id: String,
        chunk_index: u32,
        total_chunks: u32,
        media_type_str: &str,
        data: Vec<u8>,
    ) -> Result<bool, HostRpcError> {
        let now = Instant::now();
        self.expire_stale(now);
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
        if data.len() > MAX_UPLOAD_TOTAL_BYTES {
            self.remove_pending(&upload_id);
            return Err(HostRpcError::CapacityExceeded {
                message: "attachment exceeds 4 MiB upload limit".into(),
            });
        }
        if total_chunks > 1 && data.len() > REMOTE_STAGE_CHUNK_BYTES {
            self.remove_pending(&upload_id);
            return Err(HostRpcError::CapacityExceeded {
                message: "attachment chunk exceeds 512 KiB batch chunk limit".into(),
            });
        }
        if let Some(existing) = self.ready.get(&upload_id)
            && existing.owner_client_id != client_id
        {
            return Err(HostRpcError::PermissionDenied {
                message: format!("staged attachment '{upload_id}' belongs to another client"),
            });
        }
        if let Some(existing) = self.pending.get(&upload_id)
            && existing.owner_client_id != client_id
        {
            return Err(HostRpcError::PermissionDenied {
                message: format!("pending attachment '{upload_id}' belongs to another client"),
            });
        }

        if !self.pending.contains_key(&upload_id) && self.pending.len() >= MAX_PENDING_UPLOADS {
            self.evict_oldest_pending_except(&upload_id);
        }

        let prev_chunk_len = self
            .pending
            .get(&upload_id)
            .and_then(|e| e.chunks.get(chunk_index as usize))
            .and_then(Option::as_ref)
            .map_or(0, Vec::len);
        let added_bytes = data.len().saturating_sub(prev_chunk_len);
        while self.pending_total_bytes.saturating_add(added_bytes) > MAX_PENDING_TOTAL_BYTES {
            if !self.evict_oldest_pending_except(&upload_id) {
                break;
            }
        }

        let entry = self
            .pending
            .entry(upload_id.clone())
            .or_insert_with(|| PendingUpload {
                owner_client_id: client_id.to_owned(),
                media_type,
                total_chunks,
                chunks: vec![None; total_chunks as usize],
                total_bytes: 0,
                updated_at: now,
            });
        entry.updated_at = now;
        if entry.total_chunks != total_chunks || entry.media_type != media_type {
            self.remove_pending(&upload_id);
            return Err(HostRpcError::InvalidRequest {
                message: "inconsistent attachment chunk metadata".into(),
            });
        }
        let idx = chunk_index as usize;
        let old_len = entry.chunks[idx].as_ref().map_or(0, Vec::len);
        let next_total = entry
            .total_bytes
            .saturating_sub(old_len)
            .saturating_add(data.len());
        if next_total > MAX_UPLOAD_TOTAL_BYTES {
            self.remove_pending(&upload_id);
            return Err(HostRpcError::CapacityExceeded {
                message: "attachment exceeds 4 MiB upload limit".into(),
            });
        }
        let old_total = entry.total_bytes;
        entry.total_bytes = next_total;
        entry.chunks[idx] = Some(data);
        self.pending_total_bytes = self
            .pending_total_bytes
            .saturating_sub(old_total)
            .saturating_add(next_total);

        if entry.chunks.iter().any(Option::is_none) {
            return Ok(false);
        }
        let completed =
            self.remove_pending(&upload_id)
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
                owner_client_id: completed.owner_client_id,
                media_type: completed.media_type,
                bytes: assembled,
                path,
                staged_at: now,
            },
        );
        Ok(true)
    }

    /// Rejects cross-client access to any staged or pending upload ID with `PermissionDenied`.
    pub(crate) fn verify_owner(
        &mut self,
        client_id: &str,
        ids: &[String],
    ) -> Result<(), HostRpcError> {
        self.expire_stale(Instant::now());
        for id in ids {
            if let Some(entry) = self.ready.get(id)
                && entry.owner_client_id != client_id
            {
                return Err(HostRpcError::PermissionDenied {
                    message: format!("staged attachment '{id}' belongs to another client"),
                });
            }
            if let Some(entry) = self.pending.get(id)
                && entry.owner_client_id != client_id
            {
                return Err(HostRpcError::PermissionDenied {
                    message: format!("pending attachment '{id}' belongs to another client"),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn take_staged(
        &mut self,
        client_id: &str,
        ids: &[String],
    ) -> Result<Vec<(ImageMediaType, Vec<u8>)>, HostRpcError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.verify_owner(client_id, ids)?;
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
