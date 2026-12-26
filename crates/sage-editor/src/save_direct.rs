use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferSnapshotRequest, DocumentVersion, EditorBufferVersion, EditorDocument, EditorSaveResult,
    TextEncoding,
};
use sage_workspace::{Workspace, file_create::admit_created_path};

use crate::{
    content::{
        canonicalize_editor_content, effective_line_ending, encode_materialized, fingerprint,
        materialize_content, reject_unsupported_content, validate_line_ending,
    },
    filesystem::{
        DiskDocument, DiskFileStat, HeldParent, PreSwapCheck, cleanup_stale_file_temps,
        is_not_found, read_disk_document_if_present, split_contract_path, temporary_contract_path,
        wait_while_in_use,
    },
    persistence::EditorPersistence,
    projection::{ABSENT_FINGERPRINT, direct_conflict},
    resource::{normalized_resource, note_opened, opened_at},
    save::{ensure_folders, remove_folders},
};

const STALE_TEMP_AGE: Duration = Duration::from_secs(60);

enum DirectWrite {
    Saved(DocumentVersion, Option<DiskFileStat>),
    Unchanged(DocumentVersion, Option<DiskFileStat>),
    Conflict(Option<DiskDocument>),
}

/// Saves an editor buffer directly to disk via atomic temp-write + swap, bypassing SQLite
/// `editor_buffers` writes and recovery quota limits, and deleting any stale recovery row
/// only after the swap is verified on disk.
pub fn save_direct(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: BufferSnapshotRequest,
) -> AppResult<EditorSaveResult> {
    save_direct_with_stat(store, workspace, request).map(|(result, _)| result)
}

pub fn save_direct_with_stat(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: BufferSnapshotRequest,
) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
    save_direct_with_before_swap_hook(store, workspace, request, || {})
}

#[doc(hidden)]
pub fn save_direct_with_before_swap_hook(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    mut request: BufferSnapshotRequest,
    before_swap: impl FnOnce(),
) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
    if request.revision == 0 {
        return Err(AppError::InvalidRequest(
            "buffer revision must be greater than zero".into(),
        ));
    }
    validate_line_ending(&request.line_ending)?;
    request.resource = normalized_resource(workspace, &request.resource)?;
    request.content =
        canonicalize_editor_content(std::mem::take(&mut request.content), &request.line_ending);
    reject_unsupported_content(&request.content)?;

    let (text_fp, outcome) = {
        let materialized = materialize_content(&request.content, &request.line_ending);
        let materialized_fp = fingerprint(materialized.as_bytes());
        let encoded = match encode_materialized(&materialized, request.encoding) {
            Ok(encoded) => encoded,
            Err(error) => {
                drop(materialized);
                persist_on_failure(store, workspace, &request, &materialized_fp);
                return Err(error);
            }
        };
        let written_fp = fingerprint(&encoded);
        let text_fp = if request.encoding == TextEncoding::Utf8 {
            written_fp.clone()
        } else {
            materialized_fp
        };
        let outcome = if request.base.fingerprint == ABSENT_FINGERPRINT {
            create_direct_bytes(store, workspace, &request, &encoded, &written_fp, &text_fp)?
        } else {
            replace_direct_bytes(
                store,
                workspace,
                &request,
                &encoded,
                &written_fp,
                &text_fp,
                before_swap,
            )?
        };
        (text_fp, outcome)
    };

    Ok(match outcome {
        DirectWrite::Conflict(disk) => (direct_conflict(request, text_fp, disk), None),
        DirectWrite::Unchanged(version, stat) => (
            EditorSaveResult {
                outcome: "unchanged".into(),
                document: saved_clean_document(workspace, request, version),
            },
            stat,
        ),
        DirectWrite::Saved(version, stat) => (
            EditorSaveResult {
                outcome: "saved".into(),
                document: saved_clean_document(workspace, request, version),
            },
            stat,
        ),
    })
}

fn replace_direct_bytes(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    encoded: &[u8],
    written_fp: &str,
    text_fp: &str,
    before_swap: impl FnOnce(),
) -> AppResult<DirectWrite> {
    let result = replace_direct_inner(store, workspace, request, encoded, written_fp, before_swap);
    if result.is_err() || matches!(result, Ok(DirectWrite::Conflict(_))) {
        persist_on_failure(store, workspace, request, text_fp);
    }
    result
}

fn replace_direct_inner(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    encoded: &[u8],
    written_fp: &str,
    before_swap: impl FnOnce(),
) -> AppResult<DirectWrite> {
    let encoded_len = encoded.len() as u64;
    let path = request.resource.relative_path.clone();
    let (parent_path, file_name) = split_contract_path(&path);
    let parent = match HeldParent::open(workspace, parent_path) {
        Ok(parent) => parent,
        Err(error) if is_not_found(&error) => return Ok(DirectWrite::Conflict(None)),
        Err(error) => return Err(error),
    };
    cleanup_stale_file_temps(
        workspace,
        &parent,
        parent_path,
        file_name,
        None,
        STALE_TEMP_AGE,
    );

    let permissions =
        match parent.read_pre_swap(file_name, &request.base.fingerprint, written_fp)? {
            PreSwapCheck::Conflict(disk) => return Ok(DirectWrite::Conflict(disk)),
            PreSwapCheck::Unchanged(stat) => {
                store.delete_editor_buffer(workspace.project_id(), &request.resource)?;
                let modified_at = stat.modified_nanos.map(|ns| (ns / 1_000_000) as u64);
                return Ok(DirectWrite::Unchanged(
                    DocumentVersion {
                        fingerprint: written_fp.to_owned(),
                        byte_len: stat.byte_len,
                        modified_at,
                    },
                    Some(stat),
                ));
            }
            PreSwapCheck::Ready { permissions } => permissions,
        };

    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    let installed = parent
        .write_temporary_file(temp_name, permissions, encoded)
        .inspect_err(|_| {
            let _ = parent.remove(temp_name);
        })?;
    before_swap();

    // Always re-fingerprint content before replacing so same-size, same-timestamp
    // external edits (e.g. FAT/exFAT 2s mtime or same-ms writes) are never overwritten.
    let swap = wait_while_in_use(|| {
        let (disk, identity, handle) = match parent.read_document_with_identity(file_name) {
            Ok(found) => found,
            Err(error) if is_not_found(&error) => return Ok(Some(None)),
            Err(error) => return Err(error),
        };
        drop(handle);
        if disk.version.fingerprint != request.base.fingerprint {
            return Ok(Some(Some(disk)));
        }
        parent.ensure_entry_is(file_name, identity)?;
        parent.ensure_named_by(workspace, parent_path)?;
        parent.replace(temp_name, file_name)?;
        Ok(None)
    });
    match swap {
        Ok(None) => {}
        Ok(Some(conflict)) => {
            let _ = parent.remove(temp_name);
            return Ok(DirectWrite::Conflict(conflict));
        }
        Err(error) => {
            let _ = parent.remove(temp_name);
            return Err(error);
        }
    }

    parent.sync()?;
    let (modified_at, stat) = parent
        .verify_swap_stat(
            workspace,
            parent_path,
            &path,
            file_name,
            installed,
            encoded_len,
        )
        .map_err(|_| {
            AppError::InvalidRequest(
                "the content was written, but the file's location changed during the save or \
                 could not be verified; the unsaved buffer is kept"
                    .into(),
            )
        })?;
    store.delete_editor_buffer(workspace.project_id(), &request.resource)?;

    Ok(DirectWrite::Saved(
        DocumentVersion {
            fingerprint: written_fp.to_owned(),
            byte_len: encoded_len,
            modified_at,
        },
        Some(stat),
    ))
}

fn create_direct_bytes(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    encoded: &[u8],
    written_fp: &str,
    text_fp: &str,
) -> AppResult<DirectWrite> {
    let has_recovery = store
        .editor_buffer(workspace.project_id(), &request.resource)?
        .is_some();
    let was_opened = opened_at(workspace, &request.resource).is_some();
    if !has_recovery && !was_opened {
        return Err(AppError::InvalidRequest(
            "snapshot base no longer matches disk and no durable buffer exists".into(),
        ));
    }
    let result = create_direct_inner(store, workspace, request, encoded, written_fp);
    if result.is_err() || matches!(result, Ok(DirectWrite::Conflict(_))) {
        persist_on_failure(store, workspace, request, text_fp);
    }
    result
}

fn create_direct_inner(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    encoded: &[u8],
    written_fp: &str,
) -> AppResult<DirectWrite> {
    let path = request.resource.relative_path.clone();
    if let Some(disk) = read_disk_document_if_present(workspace, &path)? {
        return Ok(DirectWrite::Conflict(Some(disk)));
    }
    admit_created_path(&path)?;
    let (parent_path, file_name) = split_contract_path(&path);
    let created_folders = ensure_folders(workspace, parent_path)?;
    let result = create_in_folder_direct(
        store,
        workspace,
        request,
        (encoded, written_fp),
        parent_path,
        file_name,
    );
    if !matches!(&result, Ok(DirectWrite::Saved(..))) {
        remove_folders(workspace, &created_folders);
    }
    result
}

fn create_in_folder_direct(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    (encoded, written_fp): (&[u8], &str),
    parent_path: &str,
    file_name: &str,
) -> AppResult<DirectWrite> {
    let path = request.resource.relative_path.clone();
    let parent = HeldParent::open(workspace, parent_path)?;
    cleanup_stale_file_temps(
        workspace,
        &parent,
        parent_path,
        file_name,
        None,
        STALE_TEMP_AGE,
    );
    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    let created = parent.create_document(file_name, temp_name, encoded);
    let _ = parent.remove(temp_name);
    if !created? {
        return Ok(DirectWrite::Conflict(read_disk_document_if_present(
            workspace, &path,
        )?));
    }
    parent.sync()?;
    let stat = parent.stat_entry(file_name)?.ok_or_else(|| {
        AppError::InvalidRequest("the file was created, but disappeared before verification".into())
    })?;
    if stat.1 != encoded.len() as u64 {
        return Err(AppError::InvalidRequest(
            "the file was created, but it changed before it could be verified; the unsaved \
             buffer is kept"
                .into(),
        ));
    }
    let (modified_at, disk_stat) = parent.verify_swap_stat(
        workspace,
        parent_path,
        &path,
        file_name,
        stat.0,
        encoded.len() as u64,
    )?;
    store.delete_editor_buffer(workspace.project_id(), &request.resource)?;
    Ok(DirectWrite::Saved(
        DocumentVersion {
            fingerprint: written_fp.to_owned(),
            byte_len: encoded.len() as u64,
            modified_at,
        },
        Some(disk_stat),
    ))
}

fn persist_on_failure(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    text_fp: &str,
) {
    let has_recovery = store
        .editor_buffer(workspace.project_id(), &request.resource)
        .ok()
        .flatten()
        .is_some();
    let opened_matches = opened_at(workspace, &request.resource).as_deref()
        == Some(request.base.fingerprint.as_str());
    let disk_matches = request.base.fingerprint != ABSENT_FINGERPRINT
        && read_disk_document_if_present(workspace, &request.resource.relative_path)
            .ok()
            .flatten()
            .is_some_and(|d| d.version.fingerprint == request.base.fingerprint);
    if (has_recovery || opened_matches || disk_matches)
        && let Err(err) = store.persist_editor_buffer(workspace.project_id(), request, text_fp)
    {
        tracing::warn!(
            %err,
            path = %request.resource.relative_path,
            "failed to persist editor recovery buffer after save failure"
        );
    }
}

fn saved_clean_document(
    workspace: &Workspace,
    request: BufferSnapshotRequest,
    version: DocumentVersion,
) -> EditorDocument {
    note_opened(workspace, &request.resource, &version.fingerprint);
    let line_ending = effective_line_ending(&request.content, &request.line_ending);
    EditorDocument {
        resource: request.resource,
        base: version.clone(),
        buffer: EditorBufferVersion {
            fingerprint: version.fingerprint.clone(),
            byte_len: request.content.len() as u64,
            revision: 0,
            content: request.content,
        },
        line_ending,
        encoding: request.encoding,
        dirty: false,
        conflict: None,
        disk: version,
    }
}
