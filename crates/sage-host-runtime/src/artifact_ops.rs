//! Artifact store operations and `sage-artifacts` MCP bridge wiring.

use std::sync::Arc;

use sage_acp_service::{AcpService, ArtifactChange, ArtifactsNotice};
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput,
};
use sage_core::error::AppResult;
use sage_core::time::now_millis;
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
                let items_json = items.iter().map(artifact_summary_json).collect();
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
                Ok(ArtifactOpResponse::Read {
                    record_json: artifact_record_json(&rec),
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
                    record_json: artifact_record_json(&rec),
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
                        comment,
                        now_ms: now_millis(),
                    })
                    .map_err(map_app_error)?;
                Ok(ArtifactOpResponse::AddAnnotation {
                    annotation_json: artifact_annotation_json(&note),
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
        }
    }
}

fn artifact_summary_json(s: &ArtifactSummary) -> serde_json::Value {
    serde_json::json!({
        "id": s.id,
        "projectId": s.project_id,
        "chatId": s.chat_id,
        "turnId": s.turn_id,
        "title": s.title,
        "kind": s.kind.as_str(),
        "language": s.language,
        "summary": s.summary,
        "actionable": s.actionable,
        "version": s.version,
        "unresolvedAnnotationCount": s.unresolved_annotation_count,
        "resolvedAnnotationCount": s.resolved_annotation_count,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
        "filePath": s.file_path,
    })
}

fn artifact_annotation_json(a: &ArtifactAnnotation) -> serde_json::Value {
    serde_json::json!({
        "id": a.id,
        "projectId": a.project_id,
        "chatId": a.chat_id,
        "artifactId": a.artifact_id,
        "version": a.version,
        "quote": a.quote,
        "anchor": a.anchor,
        "comment": a.comment,
        "resolved": a.resolved,
        "createdAt": a.created_at,
        "resolvedAt": a.resolved_at,
    })
}

fn artifact_record_json(r: &ArtifactRecord) -> serde_json::Value {
    let versions: Vec<serde_json::Value> = r
        .versions
        .iter()
        .map(|v| {
            serde_json::json!({
                "version": v.version,
                "title": v.title,
                "summary": v.summary,
                "createdAt": v.created_at,
            })
        })
        .collect();
    let unresolved: Vec<serde_json::Value> = r
        .unresolved_annotations
        .iter()
        .map(artifact_annotation_json)
        .collect();
    let annotations: Vec<serde_json::Value> =
        r.annotations.iter().map(artifact_annotation_json).collect();
    serde_json::json!({
        "summary": artifact_summary_json(&r.summary),
        "content": r.content,
        "requestedVersion": r.requested_version,
        "versions": versions,
        "unresolvedAnnotations": unresolved,
        "annotations": annotations,
    })
}
