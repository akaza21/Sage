use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, PersistedEditorBuffer, ReplaceRecord},
    resource::ResourceRef,
};
use sage_editor::EditorPersistence;
use sage_workbench_store::{EditorBufferStore, ReplaceRecordStore};

pub(crate) struct SqliteEditorStore<'a>(pub(crate) &'a Database);

impl EditorPersistence for SqliteEditorStore<'_> {
    fn editor_buffer(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>> {
        self.0.editor_buffer(project_id, resource)
    }

    fn dirty_editor_buffers(
        &self,
        project_id: &str,
        root_id: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>> {
        self.0.dirty_editor_buffers(project_id, root_id)
    }

    fn persist_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .persist_editor_buffer(project_id, request, &request.content, buffer_fingerprint)
    }

    fn rebase_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .rebase_editor_buffer(project_id, request, &request.content, buffer_fingerprint)
    }

    fn apply_clean_editor_snapshot(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck> {
        self.0.apply_clean_editor_snapshot(project_id, request)
    }

    fn set_editor_pending_temp(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        temp_path: &str,
    ) -> AppResult<()> {
        self.0
            .set_editor_pending_temp(project_id, resource, temp_path)
    }

    fn clear_editor_pending_temp(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.clear_editor_pending_temp(project_id, resource)
    }

    fn delete_editor_buffer(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.delete_editor_buffer(project_id, resource)
    }

    fn record_replace_in_progress(
        &self,
        project_id: &str,
        buffer: &PersistedEditorBuffer,
    ) -> AppResult<()> {
        self.0.record_replace_in_progress(project_id, buffer)
    }

    fn delete_replace_record(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.delete_replace_record(project_id, record)
    }

    fn neutralize_replace_record(
        &self,
        project_id: &str,
        record: &ReplaceRecord,
        original: &str,
        original_fingerprint: &str,
    ) -> AppResult<()> {
        self.0
            .neutralize_replace_record(project_id, record, original, original_fingerprint)
    }

    fn keep_replace_as_unsaved(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.keep_replace_as_unsaved(project_id, record)
    }
}
