//! Wire `ArtifactOpRequest` dispatch handler (`#1386`, `#1419`).

use sage_core::artifacts::{ArtifactKind, CreateAnnotationInput, CreateArtifactInput};
use sage_core::time::now_millis;
use sage_host_protocol::rpc::{ArtifactOpRequest, ArtifactOpResponse, HostRpcError};

use crate::local_engine::{LocalHostEngine, map_app_error};

fn serialize_json<T: serde::Serialize>(value: &T) -> Result<serde_json::Value, HostRpcError> {
    serde_json::to_value(value).map_err(|err| HostRpcError::InvalidRequest {
        message: err.to_string(),
    })
}

impl LocalHostEngine {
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
                    .map(serialize_json)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ArtifactOpResponse::List { items_json })
            }
            ArtifactOpRequest::ListDigests {
                project_id,
                chat_id,
            } => {
                let digests = self
                    .list_chat_artifact_content_digests(&project_id, &chat_id)
                    .map_err(map_app_error)?
                    .into_iter()
                    .collect();
                Ok(ArtifactOpResponse::Digests { digests })
            }
            ArtifactOpRequest::Search { query, limit } => {
                let items = self
                    .search_artifacts(&query, limit)
                    .map_err(map_app_error)?;
                let items_json = items
                    .iter()
                    .map(serialize_json)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ArtifactOpResponse::List { items_json })
            }
            ArtifactOpRequest::SearchChat {
                project_id,
                chat_id,
                query,
                limit,
            } => {
                let ids = self
                    .search_chat_artifact_ids(&project_id, &chat_id, &query, limit)
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::Ids { ids })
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
                Ok(ArtifactOpResponse::Read {
                    record_json: serialize_json(&rec)?,
                })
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
                Ok(ArtifactOpResponse::Upsert {
                    record_json: serialize_json(&rec)?,
                })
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
                Ok(ArtifactOpResponse::AddAnnotation {
                    annotation_json: serialize_json(&note)?,
                })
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
                    .read_artifact_blob_range(&sha256, &ext, offset, max_bytes as usize)
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::BlobChunk {
                    bytes: chunk.bytes,
                    total_bytes: chunk.total_bytes,
                    mime: chunk.mime,
                    eof: chunk.eof,
                    version_tag: Some(chunk.version_tag),
                })
            }
        }
    }
}
