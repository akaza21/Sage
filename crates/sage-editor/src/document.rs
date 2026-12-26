use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, DocumentVersion, EditorDocument},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::{
    content::{encode_materialized, materialize_content, prepare_snapshot},
    filesystem::{
        DiskFileStat, cleanup_recorded_temp, is_not_found, read_disk_document_if_present,
        read_disk_document_with_stat, stat_disk_document,
    },
    persistence::{EditorPersistence, validate_stored_buffer},
    projection::{ABSENT_FINGERPRINT, buffered_document, deleted_document, disk_version},
    resource::{admits_unbuffered_snapshot, normalized_resource, note_opened, opened_document},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskBaseline {
    pub content: String,
    pub line_ending: String,
}

pub fn read_disk_baseline(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<Option<DiskBaseline>> {
    let resource = normalized_resource(workspace, resource)?;
    let disk = match read_disk_document_if_present(workspace, &resource.relative_path) {
        Ok(disk) => disk,
        Err(err) => {
            tracing::warn!(
                %err,
                path = %resource.relative_path,
                "transient error reading disk baseline for dirty buffer"
            );
            return Ok(None);
        }
    };
    Ok(disk.map(|d| DiskBaseline {
        content: d.canonical_content,
        line_ending: d.line_ending,
    }))
}

pub fn stat_disk_file(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<Option<DiskFileStat>> {
    let resource = normalized_resource(workspace, resource)?;
    stat_disk_document(workspace, &resource.relative_path)
}

pub fn open_document(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<EditorDocument> {
    open_document_with_stat(store, workspace, resource).map(|(doc, _)| doc)
}

pub fn open_document_with_stat(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<(EditorDocument, Option<DiskFileStat>)> {
    let resource = normalized_resource(workspace, resource)?;
    let buffer = store.editor_buffer(workspace.project_id(), &resource)?;
    let Some(buffer) = buffer else {
        let (disk, stat) = read_disk_document_with_stat(workspace, &resource.relative_path)?;
        return Ok((opened_document(workspace, resource, disk), Some(stat)));
    };
    note_opened(workspace, &resource, &buffer.base_fingerprint);
    validate_stored_buffer(&buffer)?;
    let disk_with_stat = match read_disk_document_with_stat(workspace, &resource.relative_path) {
        Ok(pair) => Some(pair),
        Err(error) if is_not_found(&error) => None,
        Err(error) => return Err(error),
    };
    let Some((disk, stat)) = disk_with_stat else {
        return Ok((buffered_document(resource, None, buffer), None));
    };

    if disk.text_fingerprint == buffer.buffer_fingerprint {
        cleanup_recorded_temp(workspace, &buffer)?;
        store.delete_editor_buffer(workspace.project_id(), &resource)?;
        return Ok((opened_document(workspace, resource, disk), Some(stat)));
    }

    Ok((buffered_document(resource, Some(disk), buffer), Some(stat)))
}

pub fn version_on_disk(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<DocumentVersion> {
    let resource = normalized_resource(workspace, resource)?;
    let disk = read_disk_document_if_present(workspace, &resource.relative_path)?;
    Ok(disk_version(disk.as_ref()))
}

pub fn version_to_replace(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<DocumentVersion> {
    let version = version_on_disk(workspace, resource)?;
    if version.fingerprint == ABSENT_FINGERPRINT {
        note_opened(workspace, resource, ABSENT_FINGERPRINT);
    }
    Ok(version)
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
    if let Some(disk) = disk
        && disk_matches_base
        && disk.text_fingerprint == buffer_fingerprint
    {
        if disk.encoding == request.encoding {
            return store.apply_clean_editor_snapshot(workspace.project_id(), &request);
        }
        let materialized = materialize_content(&request.content, &request.line_ending);
        encode_materialized(&materialized, request.encoding)?;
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
            Some(disk) => opened_document(workspace, resource, disk),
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
