//! Bounded, temp-spilled chunked editor open & save transfers (`#1401`).
//!
//! Pure leaf state registry (zero imports of sibling engine modules) keeping
//! every RPC frame strictly under the 8 MiB wire limit while supporting
//! documents up to `MAX_EDITABLE_BYTES` (50 MiB). Each transfer spills payload
//! bytes into a private temp file under the host profile directory and cleans up
//! via RAII on completion, cancellation, expiry, client disconnect, or shutdown.

mod save;

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_domain::editor::{DocumentVersion, EditorDocument, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::frame::exceeds_single_editor_frame;
use sage_host_protocol::rpc::{
    EditorDocumentMeta, EditorSaveTransferMode, HostRpcError, MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES,
    WorkspaceOpResponse,
};
use sage_workspace::content_fingerprint;
use uuid::Uuid;

pub(crate) use self::save::SaveTransferBeginInput;

/// Maximum concurrent chunked editor transfers per connected client (`#1401`).
pub(crate) const MAX_ACTIVE_EDITOR_TRANSFERS_PER_CLIENT: usize = 2;
/// Maximum total concurrent chunked editor transfers across all clients (`#1401`).
pub(crate) const MAX_ACTIVE_EDITOR_TRANSFERS_TOTAL: usize = 8;
/// Default inactivity timeout before an abandoned transfer is reaped (`#1401`).
pub(crate) const DEFAULT_EDITOR_TRANSFER_TTL: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(super) struct TempSpillFile {
    path: PathBuf,
}

impl TempSpillFile {
    pub(super) fn create(dir: &Path) -> Result<(Self, File), HostRpcError> {
        ensure_staging_dir(dir)?;
        let path = dir.join(format!("xfer-{}.spill", Uuid::new_v4()));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let file = opts
            .open(&path)
            .map_err(|err| HostRpcError::InvalidRequest {
                message: format!("failed to allocate editor transfer staging file: {err}"),
            })?;
        Ok((Self { path }, file))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSpillFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn ensure_staging_dir(dir: &Path) -> Result<(), HostRpcError> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(HostRpcError::InvalidRequest {
                message: "editor transfer staging path is not a regular directory".into(),
            });
        }
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|err| HostRpcError::InvalidRequest {
        message: format!("failed to create editor transfer staging directory: {err}"),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

const MAX_TRACKED_OPEN_RANGES: usize = 512;

fn merge_covered_range(ranges: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end || ranges.len() >= MAX_TRACKED_OPEN_RANGES {
        return;
    }
    let pos = ranges.partition_point(|&(s, _)| s < start);
    ranges.insert(pos, (start, end));
    let mut i = pos.saturating_sub(1);
    while i + 1 < ranges.len() {
        if ranges[i].1 >= ranges[i + 1].0 {
            ranges[i].1 = ranges[i].1.max(ranges[i + 1].1);
            ranges.remove(i + 1);
        } else {
            i += 1;
        }
    }
}

pub(super) struct OpenTransfer {
    pub(super) spill: TempSpillFile,
    pub(super) total_bytes: u64,
    pub(super) read_ranges: Vec<(u64, u64)>,
}

pub(super) struct SaveTransfer {
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) base: DocumentVersion,
    pub(super) line_ending: String,
    pub(super) encoding: TextEncoding,
    pub(super) revision: u64,
    pub(super) as_typed: bool,
    pub(super) mode: EditorSaveTransferMode,
    pub(super) total_bytes: u64,
    pub(super) expected_sha256: String,
    pub(super) spill: TempSpillFile,
    pub(super) written_ranges: Vec<(u64, u64)>,
    pub(super) received_bytes: u64,
}

pub(super) enum TransferKind {
    Open(OpenTransfer),
    Save(Box<SaveTransfer>),
}

pub(super) struct ActiveTransfer {
    pub(super) client_id: String,
    pub(super) expires_at: Instant,
    pub(super) kind: TransferKind,
}

pub(super) struct TransferState {
    pub(super) staging_dir: PathBuf,
    pub(super) ttl: Duration,
    pub(super) transfers: HashMap<String, ActiveTransfer>,
}

impl TransferState {
    pub(super) fn prune_expired_at(&mut self, now: Instant) {
        self.transfers.retain(|_, entry| entry.expires_at > now);
    }

    pub(super) fn admit_slot(&self, client_id: &str) -> Result<(), HostRpcError> {
        if self.transfers.len() >= MAX_ACTIVE_EDITOR_TRANSFERS_TOTAL {
            return Err(HostRpcError::CapacityExceeded {
                message: format!(
                    "too many active editor transfers (limit {MAX_ACTIVE_EDITOR_TRANSFERS_TOTAL})"
                ),
            });
        }
        let client_count = self
            .transfers
            .values()
            .filter(|entry| entry.client_id == client_id)
            .count();
        if client_count >= MAX_ACTIVE_EDITOR_TRANSFERS_PER_CLIENT {
            return Err(HostRpcError::CapacityExceeded {
                message: format!(
                    "client already has {MAX_ACTIVE_EDITOR_TRANSFERS_PER_CLIENT} active editor transfers"
                ),
            });
        }
        Ok(())
    }
}

pub(crate) struct EditorTransferStore {
    pub(super) state: Mutex<TransferState>,
}

impl EditorTransferStore {
    pub(crate) fn new(staging_dir: PathBuf) -> Self {
        cleanup_stale_spill_files(&staging_dir);
        Self {
            state: Mutex::new(TransferState {
                staging_dir,
                ttl: DEFAULT_EDITOR_TRANSFER_TTL,
                transfers: HashMap::new(),
            }),
        }
    }

    pub(crate) fn set_ttl(&self, ttl: Duration) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ttl = ttl;
    }

    pub(crate) fn prune_expired(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.prune_expired_at(Instant::now());
    }

    pub(crate) fn cancel_client(&self, client_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .transfers
            .retain(|_, entry| entry.client_id != client_id);
    }

    pub(crate) fn clear_all(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .transfers
            .clear();
    }

    pub(crate) fn active_count(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.prune_expired_at(Instant::now());
        state.transfers.len()
    }

    pub(crate) fn staging_dir(&self) -> PathBuf {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .staging_dir
            .clone()
    }

    pub(crate) fn begin_open(
        &self,
        client_id: &str,
        doc: EditorDocument,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        if !exceeds_single_editor_frame(&doc.buffer.content) {
            return Ok(WorkspaceOpResponse::EditorDocument(doc));
        }
        let staging_dir = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.prune_expired_at(Instant::now());
            state.admit_slot(client_id)?;
            state.staging_dir.clone()
        };

        let raw_bytes = doc.buffer.content.as_bytes();
        let total_bytes = raw_bytes.len() as u64;
        let sha256 = content_fingerprint(raw_bytes);
        let meta = EditorDocumentMeta::from_document(&doc, sha256.clone());

        let (spill, mut file) = TempSpillFile::create(&staging_dir)?;
        file.write_all(raw_bytes)
            .and_then(|()| file.flush())
            .map_err(|err| HostRpcError::InvalidRequest {
                message: format!("failed to stage editor open transfer: {err}"),
            })?;
        drop(file);
        drop(doc);

        let transfer_id = Uuid::new_v4().to_string();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.prune_expired_at(Instant::now());
        state.admit_slot(client_id)?;
        let expires_at = Instant::now() + state.ttl;
        state.transfers.insert(
            transfer_id.clone(),
            ActiveTransfer {
                client_id: client_id.to_owned(),
                expires_at,
                kind: TransferKind::Open(OpenTransfer {
                    spill,
                    total_bytes,
                    read_ranges: Vec::new(),
                }),
            },
        );
        Ok(WorkspaceOpResponse::EditorOpenTransferReady {
            transfer_id,
            meta: Box::new(meta),
            total_bytes,
            sha256,
            max_chunk_bytes: MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES,
        })
    }

    pub(crate) fn read_open_chunk(
        &self,
        client_id: &str,
        transfer_id: &str,
        offset: u64,
        max_bytes: u32,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        if max_bytes == 0 {
            return Err(HostRpcError::InvalidRequest {
                message: "editor transfer chunk max_bytes must be greater than zero".into(),
            });
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        state.prune_expired_at(now);
        let ttl = state.ttl;
        let entry = state
            .transfers
            .get_mut(transfer_id)
            .ok_or_else(|| HostRpcError::NotFound {
                message: "editor open transfer not found or expired".into(),
            })?;
        if entry.client_id != client_id {
            return Err(HostRpcError::NotFound {
                message: "editor open transfer does not belong to this client".into(),
            });
        }
        let TransferKind::Open(open) = &mut entry.kind else {
            return Err(HostRpcError::InvalidRequest {
                message: "transfer ID refers to a save transfer, not an open transfer".into(),
            });
        };
        if offset > open.total_bytes {
            return Err(HostRpcError::InvalidRequest {
                message: "editor open transfer offset exceeds document length".into(),
            });
        }
        entry.expires_at = now + ttl;
        let cap = (max_bytes as usize).min(MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize);
        let remaining = (open.total_bytes - offset).min(cap as u64) as usize;
        let mut bytes = vec![0u8; remaining];
        if remaining > 0 {
            let mut file =
                File::open(open.spill.path()).map_err(|err| HostRpcError::InvalidRequest {
                    message: format!("failed to read staged editor open transfer: {err}"),
                })?;
            file.seek(SeekFrom::Start(offset))
                .and_then(|_| file.read_exact(&mut bytes))
                .map_err(|err| HostRpcError::InvalidRequest {
                    message: format!("failed to read editor transfer chunk: {err}"),
                })?;
        }
        let end = offset.saturating_add(bytes.len() as u64);
        let eof = end >= open.total_bytes;
        merge_covered_range(&mut open.read_ranges, offset, end);
        let all_read = open.total_bytes == 0 || open.read_ranges == [(0, open.total_bytes)];
        if all_read {
            state.transfers.remove(transfer_id);
        }
        Ok(WorkspaceOpResponse::EditorTransferChunk { offset, bytes, eof })
    }

    pub(crate) fn cancel(&self, client_id: &str, transfer_id: &str) -> WorkspaceOpResponse {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.prune_expired_at(Instant::now());
        if state
            .transfers
            .get(transfer_id)
            .is_some_and(|entry| entry.client_id == client_id)
        {
            state.transfers.remove(transfer_id);
        }
        WorkspaceOpResponse::Ack
    }
}

fn cleanup_stale_spill_files(dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("spill") {
            let _ = fs::remove_file(path);
        }
    }
}
