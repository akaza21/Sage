use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, EditorSaveResult};
use sage_workspace::{Workspace, file_create::admit_created_path};

use crate::{
    content::prepare_snapshot,
    document::open_document,
    filesystem::{cleanup_recorded_temp, read_disk_document_if_present},
    persistence::EditorPersistence,
    projection::{
        ABSENT_FINGERPRINT, buffered_document, clean_document, deleted_conflict, deleted_document,
        disk_version, external_change_conflict,
    },
    resource::{normalized_resource, opened_at, opened_document},
};

pub fn rebase_buffer(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    mut request: BufferRebaseRequest,
) -> AppResult<EditorSaveResult> {
    let resource = normalized_resource(workspace, &request.resource)?;
    let buffer_fingerprint =
        prepare_snapshot(&mut request.content, &request.line_ending, request.revision)?;

    let durable_buffer = store.editor_buffer(workspace.project_id(), &resource)?;
    let mut disk = read_disk_document_if_present(workspace, &resource.relative_path)?;
    let base = disk_version(disk.as_ref());
    if base.fingerprint != request.expected_disk.fingerprint {
        if let Some(disk) = disk.take_if(|disk| disk.holds(&buffer_fingerprint, request.encoding)) {
            if let Some(buffer) = &durable_buffer {
                cleanup_recorded_temp(workspace, buffer)?;
                store.delete_editor_buffer(workspace.project_id(), &resource)?;
            }
            return Ok(EditorSaveResult {
                outcome: "matched".into(),
                document: opened_document(workspace, resource, disk),
            });
        }
        let mut document = match (disk, durable_buffer) {
            (disk, Some(buffer)) => buffered_document(resource, disk, buffer),
            (Some(disk), None) => clean_document(resource, disk),
            (None, None) => deleted_document(resource),
        };
        // The editor's text differs from disk as it is now, even where disk
        // went back to the recovery copy's base: that copy may be older than
        // the editor, so it is never a reason to drop the banner.
        if document.conflict.is_none() {
            document.conflict = Some(if document.disk.fingerprint == ABSENT_FINGERPRINT {
                deleted_conflict()
            } else {
                external_change_conflict()
            });
        }
        return Ok(EditorSaveResult {
            outcome: "conflict".into(),
            document,
        });
    }
    if disk.is_none() {
        if durable_buffer.is_none() && opened_at(workspace, &resource).is_none() {
            return Err(AppError::InvalidRequest(
                "only a File opened in the editor can be kept after it was deleted".into(),
            ));
        }
        admit_created_path(&resource.relative_path)?;
    }
    if let Some(buffer) = &durable_buffer {
        cleanup_recorded_temp(workspace, buffer)?;
    }
    if let Some(disk) = disk.filter(|disk| disk.holds(&buffer_fingerprint, request.encoding)) {
        store.delete_editor_buffer(workspace.project_id(), &resource)?;
        return Ok(EditorSaveResult {
            outcome: "rebased".into(),
            document: opened_document(workspace, resource, disk),
        });
    }
    let snapshot = BufferSnapshotRequest {
        resource: resource.clone(),
        base,
        line_ending: request.line_ending,
        encoding: request.encoding,
        content: request.content,
        revision: request.revision,
    };
    store.rebase_editor_buffer(workspace.project_id(), &snapshot, &buffer_fingerprint)?;
    open_document(store, workspace, &resource).map(|document| EditorSaveResult {
        outcome: "rebased".into(),
        document,
    })
}
