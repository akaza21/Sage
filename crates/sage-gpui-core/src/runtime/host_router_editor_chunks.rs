//! Chunked remote editor upload/download and conditional open helpers (`#1401`, `#1402`).

use super::BackendRuntime;
use super::host_router_editor_transfer::{EditorConditionalOpen, EditorSaveOutcome};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DocumentVersion, EditorDocument, EditorSaveResult, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    EditorDocumentMeta, EditorSaveTransferMode, HostRequest, HostResponse,
    MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES, MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS, WorkspaceOpRequest,
    WorkspaceOpResponse,
};
use sage_workspace::content_fingerprint;

impl BackendRuntime {
    #[expect(
        clippy::too_many_arguments,
        reason = "chunked transfer begin carries exact wire fields without intermediate allocation"
    )]
    pub(super) fn remote_save_chunked(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
        base: DocumentVersion,
        line_ending: String,
        encoding: TextEncoding,
        revision: u64,
        as_typed: bool,
        mode: EditorSaveTransferMode,
        compact_receipt: bool,
        content: &str,
    ) -> AppResult<EditorSaveOutcome> {
        let bytes = content.as_bytes();
        let sha256 = content_fingerprint(bytes);
        let begin_resp = self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorSaveTransferBegin {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
                base,
                line_ending,
                encoding,
                revision,
                as_typed,
                mode,
                total_bytes: bytes.len() as u64,
                sha256,
            },
        )?;
        let WorkspaceOpResponse::EditorSaveTransferAccepted {
            transfer_id,
            max_chunk_bytes,
        } = begin_resp
        else {
            return Err(AppError::InvalidRequest(
                "unexpected EditorSaveTransferBegin response".into(),
            ));
        };
        let chunk_size =
            (max_chunk_bytes as usize).clamp(4096, MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize);
        let upload_res = self.tokio_handle().block_on(async {
            use tokio::task::JoinSet;
            let mut in_flight: JoinSet<AppResult<()>> = JoinSet::new();
            let mut offset = 0usize;
            while offset < bytes.len() {
                while in_flight.len() >= MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS {
                    if let Some(done) = in_flight.join_next().await {
                        done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
                    }
                }
                let end = offset.saturating_add(chunk_size).min(bytes.len());
                let chunk = bytes[offset..end].to_vec();
                let chunk_offset = offset as u64;
                let rt = self.clone();
                let tid = transfer_id.clone();
                in_flight.spawn(async move {
                    let _ = rt
                        .call_host(
                            host_id,
                            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferChunk {
                                transfer_id: tid,
                                offset: chunk_offset,
                                bytes: chunk,
                            }),
                        )
                        .await?;
                    Ok(())
                });
                offset = end;
            }
            while let Some(done) = in_flight.join_next().await {
                done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
            }
            Ok::<(), AppError>(())
        });
        if let Err(err) = upload_res {
            let _ = self.remote_workspace_op(
                host_id,
                WorkspaceOpRequest::EditorTransferCancel { transfer_id },
            );
            return Err(err);
        }
        let resp = self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorSaveTransferCommit {
                transfer_id,
                compact_receipt,
            },
        )?;
        self.decode_save_wire_response(host_id, resp)
    }

    pub(super) fn decode_save_wire_response(
        &self,
        host_id: HostId,
        resp: WorkspaceOpResponse,
    ) -> AppResult<EditorSaveOutcome> {
        match resp {
            WorkspaceOpResponse::EditorSaveReceipt(receipt) => {
                Ok(EditorSaveOutcome::CompactReceipt(receipt))
            }
            WorkspaceOpResponse::EditorSave(saved) | WorkspaceOpResponse::EditorRebase(saved) => {
                Ok(EditorSaveOutcome::Full(saved))
            }
            WorkspaceOpResponse::EditorOpenTransferReady {
                transfer_id,
                meta,
                total_bytes,
                sha256,
                max_chunk_bytes,
            } => {
                let document = self.remote_download_editor_chunks(
                    host_id,
                    transfer_id,
                    *meta,
                    total_bytes,
                    &sha256,
                    max_chunk_bytes,
                )?;
                let outcome = if document.conflict.is_some() {
                    "conflict"
                } else {
                    "saved"
                };
                Ok(EditorSaveOutcome::Full(EditorSaveResult {
                    outcome: outcome.into(),
                    document,
                }))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected editor save response".into(),
            )),
        }
    }

    pub(super) fn remote_open_editor_if_changed(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
        known_version: Option<&DocumentVersion>,
    ) -> AppResult<EditorConditionalOpen> {
        let caps = match host_id {
            HostId::Remote(iid) => self.remote_host_capabilities(iid).unwrap_or_default(),
            HostId::Local => Default::default(),
        };
        let wire_known = caps
            .conditional_editor_open
            .then_some(known_version)
            .flatten();

        if caps.chunked_editor_transfer {
            return match self.remote_workspace_op(
                host_id,
                WorkspaceOpRequest::EditorOpenTransferBegin {
                    project_id: project_id.to_owned(),
                    resource: resource.clone(),
                    known_version: wire_known.cloned(),
                },
            )? {
                WorkspaceOpResponse::EditorUnchanged {
                    disk,
                    base,
                    line_ending,
                    encoding,
                } => Ok(EditorConditionalOpen::Unchanged {
                    disk,
                    base,
                    line_ending,
                    encoding,
                    stat: None,
                }),
                WorkspaceOpResponse::EditorDeleted { disk } => {
                    Ok(EditorConditionalOpen::Deleted { disk: Some(disk) })
                }
                WorkspaceOpResponse::EditorDocument(doc) => Ok(EditorConditionalOpen::Changed {
                    document: Box::new(doc),
                    stat: None,
                }),
                WorkspaceOpResponse::EditorOpenTransferReady {
                    transfer_id,
                    meta,
                    total_bytes,
                    sha256,
                    max_chunk_bytes,
                } => {
                    let doc = self.remote_download_editor_chunks(
                        host_id,
                        transfer_id,
                        *meta,
                        total_bytes,
                        &sha256,
                        max_chunk_bytes,
                    )?;
                    Ok(EditorConditionalOpen::Changed {
                        document: Box::new(doc),
                        stat: None,
                    })
                }
                _ => Err(AppError::InvalidRequest(
                    "unexpected EditorOpenTransferBegin response".into(),
                )),
            };
        }

        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorOpen {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
                known_version: wire_known.cloned(),
            },
        )? {
            WorkspaceOpResponse::EditorUnchanged {
                disk,
                base,
                line_ending,
                encoding,
            } => Ok(EditorConditionalOpen::Unchanged {
                disk,
                base,
                line_ending,
                encoding,
                stat: None,
            }),
            WorkspaceOpResponse::EditorDeleted { disk } => {
                Ok(EditorConditionalOpen::Deleted { disk: Some(disk) })
            }
            WorkspaceOpResponse::EditorDocument(doc) => Ok(EditorConditionalOpen::Changed {
                document: Box::new(doc),
                stat: None,
            }),
            _ => Err(AppError::InvalidRequest(
                "unexpected EditorOpen response".into(),
            )),
        }
    }

    pub(super) fn remote_download_editor_chunks(
        &self,
        host_id: HostId,
        transfer_id: String,
        meta: EditorDocumentMeta,
        total_bytes: u64,
        expected_sha256: &str,
        max_chunk_bytes: u32,
    ) -> AppResult<EditorDocument> {
        let total = usize::try_from(total_bytes)
            .map_err(|_| AppError::ResourceLimit("editor transfer exceeds address space".into()))?;
        let chunk_size =
            (max_chunk_bytes as usize).clamp(4096, MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize);
        let assembled = self.tokio_handle().block_on(async {
            use tokio::task::JoinSet;
            let mut raw = vec![0u8; total];
            let mut received = 0usize;
            let mut in_flight: JoinSet<AppResult<(usize, Vec<u8>)>> = JoinSet::new();
            let mut next_offset = 0usize;
            while next_offset < total {
                let req_len = chunk_size.min(total - next_offset) as u32;
                let is_final = next_offset + req_len as usize >= total;
                let max_pending = if is_final {
                    0
                } else {
                    MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS - 1
                };
                while in_flight.len() > max_pending {
                    if let Some(done) = in_flight.join_next().await {
                        let (start, chunk) =
                            done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
                        raw[start..start + chunk.len()].copy_from_slice(&chunk);
                        received = received.saturating_add(chunk.len());
                    }
                }
                let off = next_offset as u64;
                let expected_len = req_len as usize;
                let rt = self.clone();
                let tid = transfer_id.clone();
                in_flight.spawn(async move {
                    let resp = rt
                        .call_host(
                            host_id,
                            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                                transfer_id: tid,
                                offset: off,
                                max_bytes: req_len,
                            }),
                        )
                        .await?;
                    match resp {
                        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
                            offset,
                            bytes,
                            ..
                        }) => {
                            if offset != off || bytes.len() != expected_len {
                                return Err(AppError::InvalidRequest(
                                    "remote editor transfer chunk offset mismatch".into(),
                                ));
                            }
                            Ok((off as usize, bytes))
                        }
                        _ => Err(AppError::InvalidRequest(
                            "unexpected EditorOpenTransferChunk response".into(),
                        )),
                    }
                });
                next_offset = next_offset.saturating_add(req_len as usize);
            }
            while let Some(done) = in_flight.join_next().await {
                let (start, chunk) =
                    done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
                raw[start..start + chunk.len()].copy_from_slice(&chunk);
                received = received.saturating_add(chunk.len());
            }
            if received != total {
                return Err(AppError::InvalidRequest(
                    "remote editor transfer incomplete".into(),
                ));
            }
            Ok::<Vec<u8>, AppError>(raw)
        });
        let raw = match assembled {
            Ok(raw) => raw,
            Err(err) => {
                let _ = self.remote_workspace_op(
                    host_id,
                    WorkspaceOpRequest::EditorTransferCancel { transfer_id },
                );
                return Err(err);
            }
        };
        if raw.len() as u64 != total_bytes || content_fingerprint(&raw) != expected_sha256 {
            return Err(AppError::InvalidRequest(
                "remote editor transfer integrity check failed".into(),
            ));
        }
        let text = String::from_utf8(raw).map_err(|_| {
            AppError::InvalidRequest("remote editor transfer is not valid UTF-8".into())
        })?;
        Ok(meta.into_document(text))
    }
}
