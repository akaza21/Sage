use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, PersistedEditorBuffer, ReplaceRecord},
    resource::ResourceRef,
};

use crate::content::{
    fingerprint, materialize_content, reject_oversized_materialized, reject_unsupported_content,
    validate_line_ending,
};

/// Durable editor operations supplied by the host. Implementations enforce revision,
/// project capacity and transactional replace-record ownership.
pub trait EditorPersistence {
    fn editor_buffer(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>>;

    fn dirty_editor_buffers(
        &self,
        project_id: &str,
        root_id: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>>;

    fn persist_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck>;

    fn rebase_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck>;

    fn apply_clean_editor_snapshot(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck>;

    fn set_editor_pending_temp(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        temp_path: &str,
    ) -> AppResult<()>;

    fn clear_editor_pending_temp(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()>;

    fn delete_editor_buffer(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()>;

    fn record_replace_in_progress(
        &self,
        project_id: &str,
        buffer: &PersistedEditorBuffer,
    ) -> AppResult<()>;

    fn delete_replace_record(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()>;

    fn neutralize_replace_record(
        &self,
        project_id: &str,
        record: &ReplaceRecord,
        original: &str,
        original_fingerprint: &str,
    ) -> AppResult<()>;

    fn keep_replace_as_unsaved(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()>;
}

pub(crate) fn validate_stored_buffer(buffer: &PersistedEditorBuffer) -> AppResult<()> {
    validate_line_ending(&buffer.line_ending)?;
    reject_unsupported_content(&buffer.content)?;
    if buffer.byte_len != buffer.content.len() as u64 {
        return Err(AppError::InvalidRequest(
            "durable editor buffer byte length is inconsistent".into(),
        ));
    }
    let materialized = materialize_content(&buffer.content, &buffer.line_ending);
    reject_oversized_materialized(materialized.as_bytes())?;
    if fingerprint(materialized.as_bytes()) != buffer.buffer_fingerprint {
        return Err(AppError::InvalidRequest(
            "durable editor buffer fingerprint is inconsistent".into(),
        ));
    }
    Ok(())
}
