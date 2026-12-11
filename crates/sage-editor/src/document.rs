use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, EditorDocument},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::{
    content::prepare_snapshot,
    filesystem::{cleanup_recorded_temp, read_disk_document, read_disk_document_if_present},
    persistence::{EditorPersistence, validate_stored_buffer},
    projection::{buffered_document, clean_document, deleted_document, disk_version},
    resource::{admits_unbuffered_snapshot, normalized_resource, note_opened},
};

pub fn open_document(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<EditorDocument> {
    let resource = normalized_resource(workspace, resource)?;
    let buffer = store.editor_buffer(workspace.project_id(), &resource)?;
    let Some(buffer) = buffer else {
        let disk = read_disk_document(workspace, &resource.relative_path)?;
        note_opened(workspace, &resource, &disk.version.fingerprint);
        return Ok(clean_document(resource, disk));
    };
    note_opened(workspace, &resource, &buffer.base_fingerprint);
    validate_stored_buffer(&buffer)?;
    let Some(disk) = read_disk_document_if_present(workspace, &resource.relative_path)? else {
        return Ok(buffered_document(resource, None, buffer));
    };

    if disk.version.fingerprint == buffer.buffer_fingerprint {
        cleanup_recorded_temp(workspace, &buffer)?;
        store.delete_editor_buffer(workspace.project_id(), &resource)?;
        return Ok(clean_document(resource, disk));
    }

    Ok(buffered_document(resource, Some(disk), buffer))
}

pub fn snapshot_buffer(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    mut request: BufferSnapshotRequest,
) -> AppResult<BufferSnapshotAck> {
    request.resource = normalized_resource(workspace, &request.resource)?;
    let buffer_fingerprint =
        prepare_snapshot(&mut request.content, &request.line_ending, request.revision)?;

    let durable_buffer = store.editor_buffer(workspace.project_id(), &request.resource)?;
    let disk = read_disk_document_if_present(workspace, &request.resource.relative_path)?;
    let disk_matches_base = disk_version(disk.as_ref()).fingerprint == request.base.fingerprint;
    if durable_buffer.is_none()
        && !admits_unbuffered_snapshot(workspace, &request.resource, &request.base, disk.as_ref())
    {
        return Err(AppError::InvalidRequest(
            "snapshot base no longer matches disk and no durable buffer exists".into(),
        ));
    }
    if disk_matches_base && buffer_fingerprint == request.base.fingerprint {
        return store.apply_clean_editor_snapshot(workspace.project_id(), &request);
    }

    store.persist_editor_buffer(workspace.project_id(), &request, &buffer_fingerprint)
}

pub fn discard_document(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<EditorDocument> {
    let resource = normalized_resource(workspace, resource)?;
    if let Some(buffer) = store.editor_buffer(workspace.project_id(), &resource)? {
        cleanup_recorded_temp(workspace, &buffer)?;
    }
    store.delete_editor_buffer(workspace.project_id(), &resource)?;
    Ok(
        match read_disk_document_if_present(workspace, &resource.relative_path)? {
            Some(disk) => clean_document(resource, disk),
            None => deleted_document(resource),
        },
    )
}

/// A File that is gone is not reloaded as empty: the buffer stays and the
/// document comes back deleted.
pub fn revert_document(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<EditorDocument> {
    let resource = normalized_resource(workspace, resource)?;
    if read_disk_document_if_present(workspace, &resource.relative_path)?.is_some() {
        return discard_document(store, workspace, &resource);
    }
    match store.editor_buffer(workspace.project_id(), &resource)? {
        Some(buffer) => {
            validate_stored_buffer(&buffer)?;
            Ok(buffered_document(resource, None, buffer))
        }
        None => Ok(deleted_document(resource)),
    }
}
