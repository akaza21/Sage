//! Thin runtime facade over `crates/sage-db/src/artifacts/` (`artifacts.db`)
//! plus `sage-artifacts` MCP lifecycle wiring.

use std::sync::Arc;

use sage_acp_service::AcpService;
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput, UpdateArtifactInput,
};
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use tokio::sync::broadcast;

use super::{BackendEvent, BackendRuntime};

pub(super) fn wire_artifacts_mcp(acp: &AcpService, events: &broadcast::Sender<BackendEvent>) {
    acp.enable_artifacts_mcp();
    let tx = events.clone();
    acp.set_artifacts_notice_sink(Arc::new(move |ev| {
        let _ = tx.send(BackendEvent::ArtifactsChanged {
            project_id: ev.project_id,
            chat_id: ev.chat_id,
        });
    }));
}

impl BackendRuntime {
    pub fn list_chat_artifacts(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        self.inner
            .database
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
        self.inner
            .database
            .artifacts()
            .read_artifact(project_id, chat_id, artifact_id, version)
    }

    pub fn upsert_chat_artifact(&self, input: &CreateArtifactInput) -> AppResult<ArtifactRecord> {
        let record = self.inner.database.artifacts().create_artifact(input)?;
        self.emit(BackendEvent::ArtifactsChanged {
            project_id: record.summary.project_id.clone(),
            chat_id: record.summary.chat_id.clone(),
        });
        Ok(record)
    }

    pub fn update_chat_artifact(&self, input: &UpdateArtifactInput) -> AppResult<ArtifactRecord> {
        let record = self.inner.database.artifacts().update_artifact(input)?;
        self.emit(BackendEvent::ArtifactsChanged {
            project_id: record.summary.project_id.clone(),
            chat_id: record.summary.chat_id.clone(),
        });
        Ok(record)
    }

    pub fn list_artifact_annotations(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
    ) -> AppResult<Vec<ArtifactAnnotation>> {
        self.inner
            .database
            .artifacts()
            .list_annotations(project_id, chat_id, artifact_id)
    }

    pub fn add_artifact_annotation(
        &self,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        let note = self.inner.database.artifacts().create_annotation(input)?;
        self.emit(BackendEvent::ArtifactsChanged {
            project_id: note.project_id.clone(),
            chat_id: note.chat_id.clone(),
        });
        Ok(note)
    }

    pub fn resolve_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        resolved: bool,
    ) -> AppResult<bool> {
        let changed = self.inner.database.artifacts().set_annotation_resolved(
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
            resolved,
            now_millis(),
        )?;
        if changed {
            self.emit(BackendEvent::ArtifactsChanged {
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
        let deleted = self.inner.database.artifacts().delete_annotation(
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
        )?;
        if deleted {
            self.emit(BackendEvent::ArtifactsChanged {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            });
        }
        Ok(deleted)
    }
}
