//! Chunked remote editor upload/download and conditional open helpers (`#1401`, `#1402`).

use super::BackendRuntime;
use super::host_router_editor_transfer::{EditorConditionalOpen, EditorSaveOutcome};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DocumentVersion, EditorDocument, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    EditorDocumentMeta, EditorSaveTransferMode, HostRequest, HostResponse,
    MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES, MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS, WorkspaceOpRequest,
    WorkspaceOpResponse,
};

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut msg = bytes.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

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
        let sha256 = sha256_hex(bytes);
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
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorSaveTransferCommit {
                transfer_id,
                compact_receipt,
            },
        )? {
            WorkspaceOpResponse::EditorSaveReceipt(receipt) => {
                Ok(EditorSaveOutcome::CompactReceipt(receipt))
            }
            WorkspaceOpResponse::EditorSave(saved) => Ok(EditorSaveOutcome::Full(saved)),
            WorkspaceOpResponse::EditorRebase(saved) => Ok(EditorSaveOutcome::Full(saved)),
            _ => Err(AppError::InvalidRequest(
                "unexpected EditorSaveTransferCommit response".into(),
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

    fn remote_download_editor_chunks(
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
            let mut parts: Vec<(u64, Vec<u8>)> = Vec::new();
            let mut in_flight: JoinSet<AppResult<(u64, Vec<u8>)>> = JoinSet::new();
            let mut next_offset = 0usize;
            while next_offset < total {
                while in_flight.len() >= MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS {
                    if let Some(done) = in_flight.join_next().await {
                        parts.push(done.map_err(|e| AppError::InvalidRequest(e.to_string()))??);
                    }
                }
                let req_len = chunk_size.min(total - next_offset) as u32;
                let off = next_offset as u64;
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
                        }) => Ok((offset, bytes)),
                        _ => Err(AppError::InvalidRequest(
                            "unexpected EditorOpenTransferChunk response".into(),
                        )),
                    }
                });
                next_offset = next_offset.saturating_add(req_len as usize);
            }
            while let Some(done) = in_flight.join_next().await {
                parts.push(done.map_err(|e| AppError::InvalidRequest(e.to_string()))??);
            }
            parts.sort_by_key(|(off, _)| *off);
            let mut buf = Vec::with_capacity(total);
            for (off, chunk) in parts {
                if off != buf.len() as u64 {
                    return Err(AppError::InvalidRequest(
                        "remote editor transfer chunk offset mismatch".into(),
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            Ok::<Vec<u8>, AppError>(buf)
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
        if raw.len() as u64 != total_bytes || sha256_hex(&raw) != expected_sha256 {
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
