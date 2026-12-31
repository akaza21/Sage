//! Pure leaf save-transfer staging, range tracking, and SHA-256/UTF-8 verification (`#1401`).

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::PoisonError;
use std::time::Instant;

use sage_core::artifacts::is_valid_sha256_hex;
use sage_domain::editor::{DocumentVersion, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::rpc::{
    EditorSaveTransferMode, HostRpcError, MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES, WorkspaceOpResponse,
};
use sage_workspace::{MAX_EDITABLE_BYTES, content_fingerprint};
use uuid::Uuid;

use super::{ActiveTransfer, EditorTransferStore, SaveTransfer, TempSpillFile, TransferKind};

pub(crate) struct SaveTransferBeginInput {
    pub(crate) project_id: String,
    pub(crate) resource: ResourceRef,
    pub(crate) base: DocumentVersion,
    pub(crate) line_ending: String,
    pub(crate) encoding: TextEncoding,
    pub(crate) revision: u64,
    pub(crate) as_typed: bool,
    pub(crate) mode: EditorSaveTransferMode,
    pub(crate) total_bytes: u64,
    pub(crate) sha256: String,
}

pub(crate) struct VerifiedSaveTransfer {
    pub(crate) project_id: String,
    pub(crate) resource: ResourceRef,
    pub(crate) base: DocumentVersion,
    pub(crate) line_ending: String,
    pub(crate) encoding: TextEncoding,
    pub(crate) revision: u64,
    pub(crate) as_typed: bool,
    pub(crate) mode: EditorSaveTransferMode,
    pub(crate) content: String,
}

fn insert_non_overlapping_range(
    ranges: &mut Vec<(u64, u64)>,
    start: u64,
    end: u64,
) -> Result<(), HostRpcError> {
    if start == end {
        return Ok(());
    }
    let pos = ranges.partition_point(|&(s, _)| s < start);
    if pos > 0 && ranges[pos - 1].1 > start {
        return Err(HostRpcError::InvalidRequest {
            message: "overlapping editor transfer chunk offset".into(),
        });
    }
    if pos < ranges.len() && end > ranges[pos].0 {
        return Err(HostRpcError::InvalidRequest {
            message: "overlapping editor transfer chunk offset".into(),
        });
    }
    ranges.insert(pos, (start, end));
    let mut i = pos.saturating_sub(1);
    while i + 1 < ranges.len() {
        if ranges[i].1 == ranges[i + 1].0 {
            ranges[i].1 = ranges[i + 1].1;
            ranges.remove(i + 1);
        } else {
            i += 1;
        }
    }
    Ok(())
}

impl EditorTransferStore {
    pub(crate) fn begin_save(
        &self,
        client_id: &str,
        input: SaveTransferBeginInput,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        if input.revision == 0 {
            return Err(HostRpcError::InvalidRequest {
                message: "buffer revision must be greater than zero".into(),
            });
        }
        if input.total_bytes > MAX_EDITABLE_BYTES {
            return Err(HostRpcError::CapacityExceeded {
                message: format!(
                    "editor save transfer exceeds {} MiB editable limit",
                    MAX_EDITABLE_BYTES / 1024 / 1024
                ),
            });
        }
        if !is_valid_sha256_hex(&input.sha256) {
            return Err(HostRpcError::InvalidRequest {
                message: "editor save transfer requires a valid lowercase SHA-256 hex digest"
                    .into(),
            });
        }

        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        state.prune_expired_at(now);
        state.admit_slot(client_id)?;
        let (spill, _file) = TempSpillFile::create(&state.staging_dir)?;
        let transfer_id = Uuid::new_v4().to_string();
        let expires_at = now + state.ttl;
        state.transfers.insert(
            transfer_id.clone(),
            ActiveTransfer {
                client_id: client_id.to_owned(),
                expires_at,
                kind: TransferKind::Save(Box::new(SaveTransfer {
                    project_id: input.project_id,
                    resource: input.resource,
                    base: input.base,
                    line_ending: input.line_ending,
                    encoding: input.encoding,
                    revision: input.revision,
                    as_typed: input.as_typed,
                    mode: input.mode,
                    total_bytes: input.total_bytes,
                    expected_sha256: input.sha256,
                    spill,
                    written_ranges: Vec::new(),
                    received_bytes: 0,
                })),
            },
        );
        Ok(WorkspaceOpResponse::EditorSaveTransferAccepted {
            transfer_id,
            max_chunk_bytes: MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES,
        })
    }

    pub(crate) fn push_save_chunk(
        &self,
        client_id: &str,
        transfer_id: &str,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        if bytes.len() > MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize {
            return Err(HostRpcError::CapacityExceeded {
                message: "editor save transfer chunk exceeds maximum chunk size".into(),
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
                message: "editor save transfer not found or expired".into(),
            })?;
        if entry.client_id != client_id {
            return Err(HostRpcError::NotFound {
                message: "editor save transfer does not belong to this client".into(),
            });
        }
        let TransferKind::Save(save) = &mut entry.kind else {
            return Err(HostRpcError::InvalidRequest {
                message: "transfer ID refers to an open transfer, not a save transfer".into(),
            });
        };
        if bytes.is_empty() && !(save.total_bytes == 0 && offset == 0) {
            return Err(HostRpcError::InvalidRequest {
                message: "empty editor save transfer chunk is only valid for empty files".into(),
            });
        }
        let end =
            offset
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| HostRpcError::InvalidRequest {
                    message: "editor save transfer offset overflow".into(),
                })?;
        if end > save.total_bytes {
            return Err(HostRpcError::InvalidRequest {
                message: "editor save transfer chunk exceeds declared total_bytes".into(),
            });
        }
        insert_non_overlapping_range(&mut save.written_ranges, offset, end)?;
        if !bytes.is_empty() {
            let mut file = OpenOptions::new()
                .write(true)
                .open(save.spill.path())
                .map_err(|err| HostRpcError::InvalidRequest {
                    message: format!("failed to open staged editor save transfer: {err}"),
                })?;
            file.seek(SeekFrom::Start(offset))
                .and_then(|_| file.write_all(&bytes))
                .map_err(|err| HostRpcError::InvalidRequest {
                    message: format!("failed to write staged editor save transfer chunk: {err}"),
                })?;
            save.received_bytes = save.received_bytes.saturating_add(bytes.len() as u64);
        }
        entry.expires_at = now + ttl;
        Ok(WorkspaceOpResponse::Ack)
    }

    pub(crate) fn take_verified_save(
        &self,
        client_id: &str,
        transfer_id: &str,
    ) -> Result<VerifiedSaveTransfer, HostRpcError> {
        let save = self.take_owned_save_transfer(client_id, transfer_id)?;
        let content = verify_and_read_staged_save(
            save.spill,
            save.total_bytes,
            save.received_bytes,
            &save.written_ranges,
            &save.expected_sha256,
        )?;
        Ok(VerifiedSaveTransfer {
            project_id: save.project_id,
            resource: save.resource,
            base: save.base,
            line_ending: save.line_ending,
            encoding: save.encoding,
            revision: save.revision,
            as_typed: save.as_typed,
            mode: save.mode,
            content,
        })
    }

    fn take_owned_save_transfer(
        &self,
        client_id: &str,
        transfer_id: &str,
    ) -> Result<SaveTransfer, HostRpcError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.prune_expired_at(Instant::now());
        match state.transfers.get(transfer_id) {
            None => {
                return Err(HostRpcError::NotFound {
                    message: "editor save transfer not found or expired".into(),
                });
            }
            Some(entry) if entry.client_id != client_id => {
                return Err(HostRpcError::NotFound {
                    message: "editor save transfer does not belong to this client".into(),
                });
            }
            Some(entry) if !matches!(entry.kind, TransferKind::Save(_)) => {
                return Err(HostRpcError::InvalidRequest {
                    message: "transfer ID refers to an open transfer, not a save transfer".into(),
                });
            }
            Some(_) => {}
        }
        match state.transfers.remove(transfer_id) {
            Some(ActiveTransfer {
                kind: TransferKind::Save(save),
                ..
            }) => Ok(*save),
            _ => Err(HostRpcError::NotFound {
                message: "editor save transfer not found".into(),
            }),
        }
    }
}

fn verify_and_read_staged_save(
    spill: TempSpillFile,
    total_bytes: u64,
    received_bytes: u64,
    written_ranges: &[(u64, u64)],
    expected_sha256: &str,
) -> Result<String, HostRpcError> {
    let complete = if total_bytes == 0 {
        received_bytes == 0
    } else {
        received_bytes == total_bytes && written_ranges == [(0, total_bytes)]
    };
    if !complete {
        return Err(HostRpcError::InvalidRequest {
            message: "editor save transfer is incomplete; disk was not modified".into(),
        });
    }
    let mut bytes = Vec::with_capacity(total_bytes as usize);
    File::open(spill.path())
        .and_then(|file| file.take(total_bytes + 1).read_to_end(&mut bytes))
        .map_err(|err| HostRpcError::InvalidRequest {
            message: format!("failed to read staged editor save transfer: {err}"),
        })?;
    drop(spill);
    if bytes.len() as u64 != total_bytes {
        return Err(HostRpcError::InvalidRequest {
            message: "staged editor save transfer length mismatch; disk was not modified".into(),
        });
    }
    if content_fingerprint(&bytes) != expected_sha256 {
        return Err(HostRpcError::InvalidRequest {
            message: "editor save transfer SHA-256 mismatch; disk was not modified".into(),
        });
    }
    String::from_utf8(bytes).map_err(|_| HostRpcError::InvalidRequest {
        message: "editor save transfer payload is not valid UTF-8; disk was not modified".into(),
    })
}
