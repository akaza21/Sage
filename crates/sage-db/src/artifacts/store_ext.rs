//! `ArtifactStore` delegator methods for annotations, catalog queries, and cleanup helpers.

use std::collections::HashMap;

use sage_core::artifacts::{ArtifactAnnotation, CreateAnnotationInput};
use sage_core::error::AppResult;

use super::{
    ArtifactCleanupPreview, ArtifactListCursor, ArtifactListPage, ArtifactStore,
    ChatArtifactOverview, OrphanReconcileReport, annotations, catalog, cleanup, cleanup_orphan,
};

impl ArtifactStore {
    pub fn count_artifacts(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let connection = self.lock()?;
        catalog::count_artifacts(&connection, project_id, chat_id)
    }

    /// Returns total counts and at most `top_limit` metadata-only rows with zero body reads (#1386).
    pub fn chat_artifact_overview(
        &self,
        project_id: &str,
        chat_id: &str,
        top_limit: usize,
    ) -> AppResult<ChatArtifactOverview> {
        let connection = self.lock()?;
        let mut overview =
            catalog::chat_artifact_overview(&connection, project_id, chat_id, top_limit)?;
        for item in &mut overview.top_items {
            item.file_path = self.existing_file_path(project_id, chat_id, &item.id, item.kind)?;
        }
        Ok(overview)
    }

    /// Keyset-paginated metadata-only listing preserving the continuation cursor (#1387).
    pub fn list_artifacts_page(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<&ArtifactListCursor>,
        limit: usize,
    ) -> AppResult<ArtifactListPage> {
        let connection = self.lock()?;
        let mut page =
            catalog::list_artifacts_page(&connection, project_id, chat_id, cursor, limit)?;
        for item in &mut page.items {
            item.file_path = self.existing_file_path(project_id, chat_id, &item.id, item.kind)?;
        }
        Ok(page)
    }

    /// Returns `artifact_id -> content_sha256` without loading artifact bodies (#1386).
    pub fn list_artifact_content_digests(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<HashMap<String, String>> {
        let connection = self.lock()?;
        catalog::list_artifact_content_digests(&connection, project_id, chat_id)
    }

    /// Bounded chat-scoped search matching metadata or leading body prefix (#1386).
    pub fn search_chat_artifact_ids(
        &self,
        project_id: &str,
        chat_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<String>> {
        let connection = self.lock()?;
        catalog::search_chat_artifact_ids(&connection, project_id, chat_id, query, limit)
    }

    pub fn list_annotations(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
    ) -> AppResult<Vec<ArtifactAnnotation>> {
        let connection = self.lock()?;
        annotations::list_annotations(&connection, project_id, chat_id, artifact_id)
    }

    pub fn create_annotation(
        &self,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        let mut connection = self.lock()?;
        annotations::create_annotation(&mut connection, input)
    }

    pub fn update_annotation_comment(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        comment: &str,
    ) -> AppResult<bool> {
        let connection = self.lock()?;
        annotations::update_annotation_comment(
            &connection,
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
            comment,
        )
    }

    pub fn set_annotation_resolved(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        resolved: bool,
        now_ms: i64,
    ) -> AppResult<bool> {
        let connection = self.lock()?;
        annotations::set_annotation_resolved(
            &connection,
            project_id,
            chat_id,
            artifact_id,
            annotation_id,
            resolved,
            now_ms,
        )
    }

    pub fn delete_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
    ) -> AppResult<bool> {
        let connection = self.lock()?;
        annotations::delete_annotation(&connection, project_id, chat_id, artifact_id, annotation_id)
    }

    /// Read-only reclaimable storage preview deduplicating shared payloads & media blobs (#1431).
    pub fn preview_reclaimable_for_chats(
        &self,
        chats: &[(&str, &str)],
    ) -> AppResult<ArtifactCleanupPreview> {
        let connection = self.lock()?;
        cleanup::preview_reclaimable_for_chats(
            &connection,
            self.files_root(),
            &self.in_memory_blobs,
            chats,
        )
    }

    /// Purges a batch of chats safely, cleaning orphaned payloads, blobs, and mirror dirs (#1431).
    pub fn purge_chats(&self, chats: &[(&str, &str)]) -> AppResult<usize> {
        let mut connection = self.lock()?;
        cleanup::purge_chats(
            &mut connection,
            self.files_root(),
            &self.in_memory_blobs,
            chats,
        )
    }

    /// Idempotent crash-recovery cleanup of orphan chats, payloads, blobs, and mirrors (#1431).
    pub fn reconcile_orphans(
        &self,
        is_live_chat: impl Fn(&str, &str) -> bool,
    ) -> AppResult<OrphanReconcileReport> {
        let mut connection = self.lock()?;
        cleanup_orphan::reconcile_orphans(
            &mut connection,
            self.files_root(),
            &self.in_memory_blobs,
            is_live_chat,
        )
    }
}
