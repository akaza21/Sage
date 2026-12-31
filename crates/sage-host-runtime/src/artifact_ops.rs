//! Artifact store operations and `sage-artifacts` MCP bridge wiring.

use std::sync::Arc;

use sage_acp_service::{AcpService, ArtifactChange, ArtifactsNotice};
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput,
};
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_db::artifacts::BlobReadChunk;
use sage_host_protocol::event::{
    HostEvent, WireArtifactChange, WireArtifactsNotice, WireUnsavedArtifact,
};
use sage_host_protocol::rpc::{ArtifactOpRequest, ArtifactOpResponse, HostRpcError};

use crate::local_engine::{LocalHostEngine, map_app_error};

fn notice_to_wire(notice: ArtifactsNotice) -> WireArtifactsNotice {
    let change = match notice.change {
        ArtifactChange::Writing(artifact) => WireArtifactChange::Writing {
            artifact: WireUnsavedArtifact {
                tool_call_id: artifact.tool_call_id,
                artifact_id: artifact.artifact_id,
                title: artifact.title,
                kind: artifact.kind.map(|k| k.as_str().to_owned()),
                language: artifact.language,
                content: artifact.content,
                open: artifact.open,
                is_patch: artifact.is_patch,
            },
        },
        ArtifactChange::Saved {
            artifact_id,
            version,
        } => WireArtifactChange::Saved {
            artifact_id,
            version,
        },
        ArtifactChange::Refused => WireArtifactChange::Refused,
    };
    WireArtifactsNotice {
        project_id: notice.project_id,
        chat_id: notice.chat_id,
        change,
    }
}

pub(crate) fn wire_artifacts_mcp(acp: &AcpService, emit: Arc<dyn Fn(HostEvent) + Send + Sync>) {
    acp.enable_artifacts_mcp();
    acp.set_artifacts_notice_sink(Arc::new(move |notice| {
        if matches!(notice.change, ArtifactChange::Saved { .. }) {
            emit(HostEvent::ArtifactsChanged {
                project_id: notice.project_id.clone(),
                chat_id: notice.chat_id.clone(),
            });
        }
        emit(HostEvent::ArtifactsNotice(notice_to_wire(notice)));
    }));
}

impl LocalHostEngine {
    pub fn list_chat_artifacts(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        self.database()
            .artifacts()
            .list_artifacts(project_id, chat_id)
    }

    pub fn search_artifacts(&self, query: &str, limit: usize) -> AppResult<Vec<ArtifactSummary>> {
        let db = self.database();
        let listed = sage_workbench_store::listed_chat_keys(db)?;
        db.artifacts()
            .search_artifacts_filtered(query, limit, |p, c| {
                listed.contains(&(p.to_owned(), c.to_owned()))
            })
    }

    pub fn read_artifact_blob(
        &self,
        sha256: &str,
        ext: &str,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<BlobReadChunk> {
        self.database()
            .artifacts()
            .read_media_blob(sha256, ext, offset, max_bytes)
    }

    pub fn resolve_artifact_blob_path(
        &self,
        sha256: &str,
        ext: &str,
    ) -> AppResult<Option<std::path::PathBuf>> {
        self.database()
            .artifacts()
            .resolve_media_blob_path(sha256, ext)
    }

    pub fn read_artifact_with_versions(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        self.database()
            .artifacts()
            .read_artifact(project_id, chat_id, artifact_id, version)
    }

    pub fn upsert_chat_artifact(&self, input: &CreateArtifactInput) -> AppResult<ArtifactRecord> {
        let record = self.database().artifacts().create_artifact(input)?;
        self.emit(HostEvent::ArtifactsChanged {
            project_id: record.summary.project_id.clone(),
            chat_id: record.summary.chat_id.clone(),
        });
        Ok(record)
    }

    pub fn add_artifact_annotation(
        &self,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        let note = self.database().artifacts().create_annotation(input)?;
        self.emit(HostEvent::ArtifactsChanged {
            project_id: note.project_id.clone(),
            chat_id: note.chat_id.clone(),
        });
        Ok(note)
    }

    pub fn update_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        comment: &str,
    ) -> AppResult<bool> {
        let changed = self.database().artifacts().update_annotation_comment(
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
            comment,
        )?;
        if changed {
            self.emit(HostEvent::ArtifactsChanged {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            });
        }
        Ok(changed)
    }

    pub fn resolve_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        resolved: bool,
    ) -> AppResult<bool> {
        let changed = self.database().artifacts().set_annotation_resolved(
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
            resolved,
            now_millis(),
        )?;
        if changed {
            self.emit(HostEvent::ArtifactsChanged {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            });
        }
        Ok(changed)
    }

    pub fn delete_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
    ) -> AppResult<bool> {
        let deleted = self.database().artifacts().delete_annotation(
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
        )?;
        if deleted {
            self.emit(HostEvent::ArtifactsChanged {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            });
        }
        Ok(deleted)
    }

    pub(crate) fn handle_artifact_op(
        &self,
        req: ArtifactOpRequest,
    ) -> Result<ArtifactOpResponse, HostRpcError> {
        match req {
            ArtifactOpRequest::List {
                project_id,
                chat_id,
            } => {
                let items = self
                    .list_chat_artifacts(&project_id, &chat_id)
                    .map_err(map_app_error)?;
                let items_json = items
                    .iter()
                    .map(|item| {
                        serde_json::to_value(item).map_err(|err| HostRpcError::InvalidRequest {
                            message: err.to_string(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ArtifactOpResponse::List { items_json })
            }
            ArtifactOpRequest::Search { query, limit } => {
                let items = self
                    .search_artifacts(&query, limit)
                    .map_err(map_app_error)?;
                let items_json = items
                    .iter()
                    .map(|item| {
                        serde_json::to_value(item).map_err(|err| HostRpcError::InvalidRequest {
                            message: err.to_string(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ArtifactOpResponse::List { items_json })
            }
            ArtifactOpRequest::Read {
                project_id,
                chat_id,
                artifact_id,
                version,
            } => {
                let rec = self
                    .read_artifact_with_versions(&project_id, &chat_id, &artifact_id, version)
                    .map_err(map_app_error)?;
                let record_json =
                    serde_json::to_value(&rec).map_err(|err| HostRpcError::InvalidRequest {
                        message: err.to_string(),
                    })?;
                Ok(ArtifactOpResponse::Read { record_json })
            }
            ArtifactOpRequest::Upsert {
                project_id,
                chat_id,
                turn_id,
                id,
                title,
                kind,
                language,
                content,
                summary,
                actionable,
            } => {
                let kind = ArtifactKind::parse(&kind).map_err(map_app_error)?;
                let rec = self
                    .upsert_chat_artifact(&CreateArtifactInput {
                        id,
                        project_id,
                        chat_id,
                        turn_id,
                        title,
                        kind,
                        language,
                        content,
                        summary,
                        actionable,
                        now_ms: now_millis(),
                    })
                    .map_err(map_app_error)?;
                let record_json =
                    serde_json::to_value(&rec).map_err(|err| HostRpcError::InvalidRequest {
                        message: err.to_string(),
                    })?;
                Ok(ArtifactOpResponse::Upsert { record_json })
            }
            ArtifactOpRequest::AddAnnotation {
                id,
                project_id,
                chat_id,
                artifact_id,
                version,
                quote,
                anchor,
                anchor_kind,
                anchor_json,
                comment,
            } => {
                let note = self
                    .add_artifact_annotation(&CreateAnnotationInput {
                        id,
                        project_id,
                        chat_id,
                        artifact_id,
                        version,
                        quote,
                        anchor,
                        anchor_kind,
                        anchor_json,
                        comment,
                        now_ms: now_millis(),
                    })
                    .map_err(map_app_error)?;
                let annotation_json =
                    serde_json::to_value(&note).map_err(|err| HostRpcError::InvalidRequest {
                        message: err.to_string(),
                    })?;
                Ok(ArtifactOpResponse::AddAnnotation { annotation_json })
            }
            ArtifactOpRequest::UpdateAnnotation {
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
                comment,
            } => {
                let changed = self
                    .update_artifact_annotation(
                        &project_id,
                        &chat_id,
                        &artifact_id,
                        &annotation_id,
                        &comment,
                    )
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::Changed { changed })
            }
            ArtifactOpRequest::ResolveAnnotation {
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
                resolved,
            } => {
                let changed = self
                    .resolve_artifact_annotation(
                        &project_id,
                        &chat_id,
                        &artifact_id,
                        &annotation_id,
                        resolved,
                    )
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::Changed { changed })
            }
            ArtifactOpRequest::DeleteAnnotation {
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
            } => {
                let changed = self
                    .delete_artifact_annotation(&project_id, &chat_id, &artifact_id, &annotation_id)
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::Changed { changed })
            }
            ArtifactOpRequest::ReadBlob {
                sha256,
                ext,
                offset,
                max_bytes,
            } => {
                let chunk = self
                    .read_artifact_blob(&sha256, &ext, offset, max_bytes as usize)
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::BlobChunk {
                    bytes: chunk.bytes,
                    total_bytes: chunk.total_bytes,
                    mime: chunk.mime,
                    eof: chunk.eof,
                })
            }
        }
    }
}
