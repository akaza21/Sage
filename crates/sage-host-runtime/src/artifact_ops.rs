//! Artifact store operations and `sage-artifacts` MCP bridge wiring (`#1386`, `#1387`, `#1389`, `#1419`).

mod wire;

use std::collections::HashMap;
use std::sync::Arc;

use sage_acp_service::{AcpService, ArtifactChange, ArtifactsNotice};
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput, CreateArtifactInput,
};
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_db::artifacts::{
    ArtifactListCursor, ArtifactListPage, ArtifactMirrorStats, BlobRangeChunk, BlobReadChunk,
    ChatArtifactOverview,
};
use sage_host_protocol::event::{
    HostEvent, WireArtifactChange, WireArtifactsNotice, WireUnsavedArtifact,
};

use crate::local_engine::LocalHostEngine;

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
        if let ArtifactChange::Saved { artifact_id, .. } = &notice.change {
            emit(HostEvent::ArtifactsChanged {
                project_id: notice.project_id.clone(),
                chat_id: notice.chat_id.clone(),
                artifact_id: Some(artifact_id.clone()),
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

    /// Zero-body count of saved artifacts for a chat (`#1386`).
    pub fn count_chat_artifacts(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        self.database()
            .artifacts()
            .count_artifacts(project_id, chat_id)
    }

    /// Zero-body Overview summary returning totals and at most `top_limit` rows (`#1386`).
    pub fn chat_artifact_overview(
        &self,
        project_id: &str,
        chat_id: &str,
        top_limit: usize,
    ) -> AppResult<ChatArtifactOverview> {
        self.database()
            .artifacts()
            .chat_artifact_overview(project_id, chat_id, top_limit)
    }

    /// Keyset-paged metadata-only artifact listing preserving the continuation cursor (`#1387`).
    pub fn list_chat_artifacts_page(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<&ArtifactListCursor>,
        limit: usize,
    ) -> AppResult<ArtifactListPage> {
        self.database()
            .artifacts()
            .list_artifacts_page(project_id, chat_id, cursor, limit)
    }

    /// Zero-body `artifact_id -> content_sha256` digests for diagram deduplication (`#1386`).
    pub fn list_chat_artifact_content_digests(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<HashMap<String, String>> {
        self.database()
            .artifacts()
            .list_artifact_content_digests(project_id, chat_id)
    }

    /// Bounded chat-scoped search matching metadata or leading body prefix (`#1386`).
    pub fn search_chat_artifact_ids(
        &self,
        project_id: &str,
        chat_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<String>> {
        self.database()
            .artifacts()
            .search_chat_artifact_ids(project_id, chat_id, query, limit)
    }

    /// Returns mirror write/skip telemetry for deduplicated artifact storage (`#1389`).
    pub fn artifact_mirror_stats(&self) -> ArtifactMirrorStats {
        self.database().artifacts().mirror_write_stats()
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

    /// Versioned single-range media blob read with strict malformed-range validation (`#1419`).
    pub fn read_artifact_blob_range(
        &self,
        sha256: &str,
        ext: &str,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<BlobRangeChunk> {
        self.database()
            .artifacts()
            .read_media_blob_range(sha256, ext, offset, max_bytes)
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
            artifact_id: Some(record.summary.id.clone()),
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
            artifact_id: Some(note.artifact_id.clone()),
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
                artifact_id: Some(artifact_id.to_owned()),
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
                artifact_id: Some(artifact_id.to_owned()),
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
                artifact_id: Some(artifact_id.to_owned()),
            });
        }
        Ok(deleted)
    }
}
