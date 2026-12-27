use sage_core::error::{AppError, AppResult};
use sage_domain::editor::RecoveredEditorBuffer;
use sage_workspace::Workspace;

use crate::{
    filesystem::{
        HeldParent, cleanup_recorded_temp, is_not_found, read_disk_document, split_contract_path,
    },
    persistence::{EditorPersistence, validate_stored_buffer},
};

/// A name on the path that is a link, or anything but a folder, is refused
/// rather than followed.
pub(super) fn ensure_folders(workspace: &Workspace, parent_path: &str) -> AppResult<Vec<String>> {
    let mut created = Vec::new();
    if parent_path.is_empty() {
        return Ok(created);
    }
    let mut existing = String::new();
    for name in parent_path.split('/') {
        let next = if existing.is_empty() {
            name.to_owned()
        } else {
            format!("{existing}/{name}")
        };
        let outcome = match HeldParent::open(workspace, &next) {
            Ok(_) => Ok(()),
            Err(error) if is_not_found(&error) => HeldParent::open(workspace, &existing)
                .and_then(|parent| match parent.create_folder(name) {
                    Ok(()) => {
                        created.push(next.clone());
                        Ok(())
                    }
                    // Created meanwhile by someone else: the walk below
                    // checks what it is.
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(error) => Err(error.into()),
                })
                .and_then(|()| HeldParent::open(workspace, &next).map(drop)),
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            remove_folders(workspace, &created);
            return Err(if is_not_found(&error) {
                error
            } else {
                AppError::InvalidRequest(format!(
                    "the folder {next} cannot be used for this File: it is a link or not a \
                     folder inside the project ({error})"
                ))
            });
        }
        existing = next;
    }
    Ok(created)
}

pub(super) fn remove_folders(workspace: &Workspace, created: &[String]) {
    for folder in created.iter().rev() {
        let (parent, name) = split_contract_path(folder);
        if let Ok(parent) = HeldParent::open(workspace, parent) {
            let _ = parent.remove_folder(name);
        }
    }
}

pub fn recover_pending_saves(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
) -> AppResult<()> {
    for buffer in store.dirty_editor_buffers(workspace.project_id(), Some(workspace.root_id()))? {
        let Some(_) = &buffer.pending_temp_path else {
            continue;
        };
        validate_stored_buffer(&buffer)?;
        cleanup_recorded_temp(workspace, &buffer)?;
        if read_disk_document(workspace, &buffer.resource.relative_path)
            .is_ok_and(|disk| disk.text_fingerprint == buffer.buffer_fingerprint)
        {
            store.delete_editor_buffer(workspace.project_id(), &buffer.resource)?;
        } else {
            store.clear_editor_pending_temp(workspace.project_id(), &buffer.resource)?;
        }
    }
    Ok(())
}

pub fn recovered_buffers(
    store: &dyn EditorPersistence,
    project_id: &str,
) -> AppResult<Vec<RecoveredEditorBuffer>> {
    store.dirty_editor_buffers(project_id, None).map(|buffers| {
        buffers
            .into_iter()
            .map(|buffer| RecoveredEditorBuffer {
                resource: buffer.resource,
                revision: buffer.revision,
            })
            .collect()
    })
}
