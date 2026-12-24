use sage_core::error::AppResult;
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, EditorDocument},
    resource::ResourceRef,
};

use crate::{
    content::prepare_snapshot,
    persistence::{EditorPersistence, validate_stored_buffer},
    projection::{buffered_document, deleted_document},
};

pub fn open_untitled(
    store: &dyn EditorPersistence,
    project_id: &str,
    resource: &ResourceRef,
) -> AppResult<EditorDocument> {
    let Some(buffer) = store.editor_buffer(project_id, resource)? else {
        return Ok(EditorDocument {
            conflict: None,
            ..deleted_document(resource.clone())
        });
    };
    validate_stored_buffer(&buffer)?;
    Ok(buffered_document(resource.clone(), None, buffer))
}

pub fn keep_untitled(
    store: &dyn EditorPersistence,
    project_id: &str,
    mut request: BufferSnapshotRequest,
) -> AppResult<BufferSnapshotAck> {
    let fingerprint =
        prepare_snapshot(&mut request.content, &request.line_ending, request.revision)?;
    store.persist_editor_buffer(project_id, &request, &fingerprint)
}
