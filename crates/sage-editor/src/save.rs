use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{EditorSaveResult, PersistedEditorBuffer, RecoveredEditorBuffer},
    resource::ResourceRef,
};
use sage_workspace::{Workspace, file_create::admit_created_path};

use crate::{
    content::{
        SaveFormatOptions, fingerprint, format_content_for_save, materialize_content,
        reject_oversized_materialized,
    },
    filesystem::{
        HeldParent, cleanup_failed_save, cleanup_recorded_temp, ensure_path_names, is_not_found,
        read_disk_document, read_disk_document_if_present, split_contract_path,
        temporary_contract_path,
    },
    persistence::{EditorPersistence, validate_stored_buffer},
    projection::{ABSENT_FINGERPRINT, conflict_result},
    resource::{normalized_resource, opened_document},
};

pub fn save_document_with_options(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
    options: SaveFormatOptions,
) -> AppResult<EditorSaveResult> {
    let resource = normalized_resource(workspace, resource)?;
    let path = resource.relative_path.clone();
    let Some(mut buffer) = store.editor_buffer(workspace.project_id(), &resource)? else {
        return Ok(EditorSaveResult {
            outcome: "unchanged".into(),
            document: opened_document(workspace, resource, read_disk_document(workspace, &path)?),
        });
    };
    validate_stored_buffer(&buffer)?;
    let materialized = apply_save_formatting(&mut buffer, options)?;

    let disk = read_disk_document_if_present(workspace, &path)?;
    if buffer.base_fingerprint == ABSENT_FINGERPRINT {
        return match disk {
            None => create_document(store, workspace, resource, buffer, &materialized),
            Some(disk) => Ok(conflict_result(resource, Some(disk), buffer)),
        };
    }
    let disk = match disk {
        Some(disk) if disk.version.fingerprint == buffer.base_fingerprint => disk,
        disk => return Ok(conflict_result(resource, disk, buffer)),
    };

    if buffer.buffer_fingerprint == buffer.base_fingerprint {
        store.delete_editor_buffer(workspace.project_id(), &resource)?;
        return Ok(EditorSaveResult {
            outcome: "unchanged".into(),
            document: opened_document(workspace, resource, disk),
        });
    }

    let (parent_path, file_name) = split_contract_path(&path);
    let parent = HeldParent::open(workspace, parent_path)?;
    // The target handle closes here, so none is open across the replace.
    let permissions = parent.open_file(file_name)?.metadata()?.permissions();
    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    store.set_editor_pending_temp(workspace.project_id(), &resource, &temp_path)?;
    let abandon =
        || cleanup_failed_save(store, workspace.project_id(), &resource, &parent, temp_name);

    let installed =
        match parent.write_temporary_file(temp_name, permissions, materialized.as_bytes()) {
            Ok(identity) => identity,
            Err(error) => {
                abandon();
                return Err(error);
            }
        };

    let (latest_disk, target_identity, target) = match parent.read_document_with_identity(file_name)
    {
        Ok(read) => read,
        Err(error) => {
            abandon();
            return Err(error);
        }
    };
    // Windows cannot replace a file while this handle is open.
    drop(target);
    if latest_disk.version.fingerprint != buffer.base_fingerprint {
        abandon();
        return Ok(conflict_result(resource, Some(latest_disk), buffer));
    }

    let replaced = parent
        .ensure_entry_is(file_name, target_identity)
        .and_then(|()| parent.ensure_named_by(workspace, parent_path))
        .and_then(|()| parent.replace(temp_name, file_name));
    if let Err(error) = replaced {
        abandon();
        return Err(error);
    }
    store.clear_editor_pending_temp(workspace.project_id(), &resource)?;
    parent.sync()?;

    // The recovery buffer is cleared only once the installed file is proven:
    // first through the held directory (its identity and bytes), then by
    // path from the verified root (the parent and the target). Until then a
    // replaced or deleted target, or a moved parent, keeps the buffer.
    let verified =
        parent
            .read_document_with_identity(file_name)
            .and_then(|(saved, identity, handle)| {
                if identity != installed || saved.version.fingerprint != buffer.buffer_fingerprint {
                    return Err(AppError::InvalidRequest(
                        "the saved file was replaced".into(),
                    ));
                }
                parent.ensure_named_by(workspace, parent_path)?;
                ensure_path_names(workspace, &path, installed)?;
                Ok((saved, handle))
            });
    let Ok((saved, _verified_target)) = verified else {
        return Err(AppError::InvalidRequest(
            "the content was written, but the file's location changed during the save or \
             could not be verified; the unsaved buffer is kept"
                .into(),
        ));
    };
    // The verified target handle and, on Windows, the parent guards stay open
    // until the recovery delete commits, so on Windows nothing can delete,
    // replace or rename the saved file or its folders in between. Unix
    // descriptors cannot prevent that; the bytes were verified at this path,
    // so a rename or delete from here on is the user moving the file after a
    // successful save and does not undo the save.
    store.delete_editor_buffer(workspace.project_id(), &resource)?;

    Ok(EditorSaveResult {
        outcome: "saved".into(),
        document: opened_document(workspace, resource, saved),
    })
}

fn create_document(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: ResourceRef,
    buffer: PersistedEditorBuffer,
    materialized: &str,
) -> AppResult<EditorSaveResult> {
    let path = resource.relative_path.clone();
    admit_created_path(&path)?;
    let (parent_path, _) = split_contract_path(&path);
    let created_folders = ensure_folders(workspace, parent_path)?;
    let result = create_in_folder(store, workspace, resource, buffer, materialized);
    if !matches!(&result, Ok(saved) if saved.outcome == "saved") {
        remove_folders(workspace, &created_folders);
    }
    result
}

fn create_in_folder(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: ResourceRef,
    buffer: PersistedEditorBuffer,
    materialized: &str,
) -> AppResult<EditorSaveResult> {
    let path = resource.relative_path.clone();
    let (parent_path, file_name) = split_contract_path(&path);
    let parent = HeldParent::open(workspace, parent_path)?;
    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    store.set_editor_pending_temp(workspace.project_id(), &resource, &temp_path)?;
    let created = parent.create_document(file_name, temp_name, materialized.as_bytes());
    cleanup_failed_save(store, workspace.project_id(), &resource, &parent, temp_name);
    if !created? {
        let disk = read_disk_document_if_present(workspace, &path)?;
        return Ok(conflict_result(resource, disk, buffer));
    }
    parent.sync()?;
    let saved = read_disk_document(workspace, &path)?;
    if saved.version.fingerprint != buffer.buffer_fingerprint {
        return Err(AppError::InvalidRequest(
            "the file was created, but it changed before it could be verified; the unsaved \
             buffer is kept"
                .into(),
        ));
    }
    store.delete_editor_buffer(workspace.project_id(), &resource)?;
    Ok(EditorSaveResult {
        outcome: "saved".into(),
        document: opened_document(workspace, resource, saved),
    })
}

/// A name on the path that is a link, or anything but a folder, is refused
/// rather than followed.
fn ensure_folders(workspace: &Workspace, parent_path: &str) -> AppResult<Vec<String>> {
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

fn remove_folders(workspace: &Workspace, created: &[String]) {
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
            .is_ok_and(|disk| disk.version.fingerprint == buffer.buffer_fingerprint)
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

fn apply_save_formatting(
    buffer: &mut PersistedEditorBuffer,
    options: SaveFormatOptions,
) -> AppResult<String> {
    let formatted = format_content_for_save(&buffer.content, options);
    let materialized = materialize_content(&formatted, &buffer.line_ending);
    reject_oversized_materialized(&materialized)?;
    if formatted != buffer.content {
        buffer.buffer_fingerprint = fingerprint(materialized.as_bytes());
        buffer.content = formatted;
    }
    Ok(materialized)
}
