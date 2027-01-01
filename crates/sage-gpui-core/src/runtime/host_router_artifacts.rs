//! Remote artifact and delegated-subthread RPC helpers for `BackendRuntime`.

use std::path::PathBuf;

use sage_acp_service::SubthreadView;
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput, MAX_ARTIFACT_BLOB_BYTES, MAX_ARTIFACT_BLOB_CHUNK_BYTES,
    MAX_WORKSPACE_PREVIEW_BYTES,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse, WorkspaceOpRequest,
    WorkspaceOpResponse,
};

use super::BackendRuntime;

impl BackendRuntime {
    pub(super) fn remote_list_chat_artifacts(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::List {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::List { items_json }) => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::List".into(),
            )),
        }
    }

    pub(super) fn remote_search_artifacts(
        &self,
        host: HostId,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Search {
                query: query.to_owned(),
                limit,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::List { items_json }) => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Search".into(),
            )),
        }
    }

    pub(super) fn remote_read_artifact(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Read {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
                artifact_id: artifact_id.to_owned(),
                version,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Read { record_json }) => {
                serde_json::from_value(record_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Read".into(),
            )),
        }
    }

    pub(super) fn remote_upsert_artifact(
        &self,
        host: HostId,
        input: &CreateArtifactInput,
    ) -> AppResult<ArtifactRecord> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                project_id: input.project_id.clone(),
                chat_id: input.chat_id.clone(),
                turn_id: input.turn_id.clone(),
                id: input.id.clone(),
                title: input.title.clone(),
                kind: input.kind.as_str().to_owned(),
                language: input.language.clone(),
                content: input.content.clone(),
                summary: input.summary.clone(),
                actionable: input.actionable,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Upsert { record_json }) => {
                serde_json::from_value(record_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Upsert".into(),
            )),
        }
    }

    pub(super) fn remote_add_annotation(
        &self,
        host: HostId,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::AddAnnotation {
                id: input.id.clone(),
                project_id: input.project_id.clone(),
                chat_id: input.chat_id.clone(),
                artifact_id: input.artifact_id.clone(),
                version: input.version,
                quote: input.quote.clone(),
                anchor: input.anchor.clone(),
                anchor_kind: input.anchor_kind.clone(),
                anchor_json: input.anchor_json.clone(),
                comment: input.comment.clone(),
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::AddAnnotation { annotation_json }) => {
                serde_json::from_value(annotation_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::AddAnnotation".into(),
            )),
        }
    }

    pub(super) fn remote_artifact_changed(
        &self,
        host: HostId,
        op: ArtifactOpRequest,
    ) -> AppResult<bool> {
        match self.call_host_blocking(host, HostRequest::ArtifactOp(op))? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Changed { changed }) => Ok(changed),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Changed".into(),
            )),
        }
    }

    pub(super) fn remote_load_delegated_subthreads(
        &self,
        host: HostId,
        project_id: &str,
        parent_chat_id: &str,
    ) -> AppResult<Vec<SubthreadView>> {
        match self.call_host_blocking(
            host,
            HostRequest::ListDelegatedSubthreads {
                project_id: project_id.to_owned(),
                parent_chat_id: parent_chat_id.to_owned(),
            },
        )? {
            HostResponse::Subthreads { items_json } => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ListDelegatedSubthreads".into(),
            )),
        }
    }

    pub(super) fn spawn_remote_subthread_action(&self, host: HostId, req: HostRequest) {
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            let _ = rt.call_host(host, req).await;
        });
    }
}

impl BackendRuntime {
    pub fn restore_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host_blocking(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .map(|_| ()),
        }
    }

    pub async fn restore_chat_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .await
                .map(|_| ()),
        }
    }

    pub fn resolve_artifact_blob_path(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
    ) -> AppResult<Option<PathBuf>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(None);
        }
        self.inner.engine.resolve_artifact_blob_path(sha256, ext)
    }

    pub fn read_artifact_blob_all(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
    ) -> AppResult<(Vec<u8>, String)> {
        let host = self.host_for_project(project_id);
        let (bytes, meta) = read_chunked(MAX_ARTIFACT_BLOB_BYTES, |offset| match host {
            HostId::Local => {
                let c = self.inner.engine.read_artifact_blob(
                    sha256,
                    ext,
                    offset,
                    MAX_ARTIFACT_BLOB_CHUNK_BYTES,
                )?;
                Ok((c.bytes, c.total_bytes, c.mime, c.eof))
            }
            remote => match self.call_host_blocking(
                remote,
                HostRequest::ArtifactOp(ArtifactOpRequest::ReadBlob {
                    sha256: sha256.to_owned(),
                    ext: ext.to_owned(),
                    offset,
                    max_bytes: MAX_ARTIFACT_BLOB_CHUNK_BYTES as u32,
                }),
            )? {
                HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
                    bytes,
                    total_bytes,
                    mime,
                    eof,
                }) => Ok((bytes, total_bytes, mime, eof)),
                _ => Err(AppError::InvalidRequest("unexpected ReadBlob".into())),
            },
        })?;
        Ok((bytes, meta))
    }

    pub fn read_workspace_preview_all(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<(Vec<u8>, String, bool)> {
        let host = self.host_for_project(project_id);
        let (bytes, (mime, is_text)) =
            read_chunked(MAX_WORKSPACE_PREVIEW_BYTES, |offset| match host {
                HostId::Local => {
                    let c = self.inner.engine.read_workspace_preview(
                        project_id,
                        resource,
                        offset,
                        MAX_ARTIFACT_BLOB_CHUNK_BYTES,
                    )?;
                    Ok((c.bytes, c.total_bytes, (c.mime, c.is_text), c.eof))
                }
                remote => match self.remote_workspace_op(
                    remote,
                    WorkspaceOpRequest::ReadPreview {
                        project_id: project_id.to_owned(),
                        resource: resource.clone(),
                        offset,
                        max_bytes: MAX_ARTIFACT_BLOB_CHUNK_BYTES as u32,
                    },
                )? {
                    WorkspaceOpResponse::PreviewChunk {
                        bytes,
                        total_bytes,
                        mime,
                        is_text,
                        eof,
                    } => Ok((bytes, total_bytes, (mime, is_text), eof)),
                    _ => Err(AppError::InvalidRequest("unexpected ReadPreview".into())),
                },
            })?;
        Ok((bytes, mime, is_text))
    }
}

fn read_chunked<M: Default>(
    limit: usize,
    mut fetch: impl FnMut(u64) -> AppResult<(Vec<u8>, u64, M, bool)>,
) -> AppResult<(Vec<u8>, M)> {
    let (mut out, mut offset, mut meta) = (Vec::new(), 0u64, None);
    for _ in 0..8 {
        let (chunk, total, chunk_meta, eof) = fetch(offset)?;
        if total > limit as u64 {
            return Err(AppError::ResourceLimit("payload exceeds 16 MiB".into()));
        }
        if meta.is_none() {
            meta = Some(chunk_meta);
        }
        let len = chunk.len() as u64;
        out.extend_from_slice(&chunk);
        if out.len() > limit {
            return Err(AppError::ResourceLimit("payload exceeds 16 MiB".into()));
        }
        offset = offset.saturating_add(len);
        if eof || len == 0 {
            break;
        }
    }
    Ok((out, meta.unwrap_or_default()))
}
