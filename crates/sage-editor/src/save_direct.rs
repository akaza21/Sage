use sage_core::error::{AppError, AppResult};
use sage_domain::{
    editor::{
        BufferSnapshotRequest, DocumentVersion, EditorBufferVersion, EditorDocument,
        EditorSaveResult, TextEncoding,
    },
    resource::ResourceRef,
};
use sage_workspace::{Workspace, detect_line_ending, file_create::admit_created_path};

use crate::{
    content::{
        canonicalize_editor_content, encode_materialized, fingerprint, materialize_content,
        reject_unsupported_content, validate_line_ending,
    },
    filesystem::{
        DiskDocument, HeldParent, PreSwapCheck, is_not_found, read_disk_document_if_present,
        split_contract_path, temporary_contract_path, wait_while_in_use,
    },
    persistence::EditorPersistence,
    projection::{ABSENT_FINGERPRINT, deleted_conflict, disk_version, external_change_conflict},
    resource::{normalized_resource, note_opened, opened_at},
    save::{ensure_folders, remove_folders},
};

enum DirectWrite {
    Saved(DocumentVersion),
    Unchanged(DocumentVersion),
    Conflict(Option<DiskDocument>),
}

/// Saves an editor buffer directly to disk via atomic temp-write + swap, bypassing SQLite
/// `editor_buffers` writes and recovery quota limits, and deleting any stale recovery row
/// only after the swap is verified on disk.
pub fn save_direct(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    mut request: BufferSnapshotRequest,
) -> AppResult<EditorSaveResult> {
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
            replace_direct_bytes(store, workspace, &request, &encoded, &written_fp, &text_fp)?
        };
        (text_fp, outcome)
    };

    Ok(match outcome {
        DirectWrite::Conflict(disk) => direct_conflict(request, text_fp, disk),
        DirectWrite::Unchanged(version) => EditorSaveResult {
            outcome: "unchanged".into(),
            document: saved_clean_document(workspace, request, version, text_fp),
        },
        DirectWrite::Saved(version) => EditorSaveResult {
            outcome: "saved".into(),
            document: saved_clean_document(workspace, request, version, text_fp),
        },
    })
}

fn replace_direct_bytes(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: &BufferSnapshotRequest,
    encoded: &[u8],
    written_fp: &str,
    text_fp: &str,
) -> AppResult<DirectWrite> {
    let result = replace_direct_inner(store, workspace, request, encoded, written_fp);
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
) -> AppResult<DirectWrite> {
    let encoded_len = encoded.len() as u64;
    let path = request.resource.relative_path.clone();
    let (parent_path, file_name) = split_contract_path(&path);
    let parent = match HeldParent::open(workspace, parent_path) {
        Ok(parent) => parent,
        Err(error) if is_not_found(&error) => return Ok(DirectWrite::Conflict(None)),
        Err(error) => return Err(error),
    };

    let (mut identity, permissions, byte_len, modified_nanos) =
        match parent.read_pre_swap(file_name, &request.base.fingerprint, written_fp)? {
            PreSwapCheck::Conflict(disk) => return Ok(DirectWrite::Conflict(disk)),
            PreSwapCheck::Unchanged {
                byte_len,
                modified_at,
            } => {
                store.delete_editor_buffer(workspace.project_id(), &request.resource)?;
                return Ok(DirectWrite::Unchanged(DocumentVersion {
                    fingerprint: written_fp.to_owned(),
                    byte_len,
                    modified_at,
                }));
            }
            PreSwapCheck::Ready {
                identity,
                permissions,
                byte_len,
                modified_nanos,
            } => (identity, permissions, byte_len, modified_nanos),
        };

    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    let installed = parent
        .write_temporary_file_hashed(temp_name, permissions, encoded)
        .inspect_err(|_| {
            let _ = parent.remove(temp_name);
        })?;

    let swap = wait_while_in_use(|| {
        let Some(stat) = parent.stat_entry(file_name)? else {
            return Ok(Some(None));
        };
        if stat != (identity, byte_len, modified_nanos) {
            let Some(disk) = read_disk_document_if_present(workspace, &path)? else {
                return Ok(Some(None));
            };
            if disk.version.fingerprint != request.base.fingerprint {
                return Ok(Some(Some(disk)));
            }
            identity = stat.0;
        }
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
    let modified_at = parent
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

    Ok(DirectWrite::Saved(DocumentVersion {
        fingerprint: written_fp.to_owned(),
        byte_len: encoded_len,
        modified_at,
    }))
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
    let opened_absent =
        opened_at(workspace, &request.resource).as_deref() == Some(ABSENT_FINGERPRINT);
    if !has_recovery && !opened_absent {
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
    if !matches!(&result, Ok(DirectWrite::Saved(_))) {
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
    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    let created = parent.create_document_hashed(file_name, temp_name, encoded);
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
    let modified_at = parent.verify_swap_stat(
        workspace,
        parent_path,
        &path,
        file_name,
        stat.0,
        encoded.len() as u64,
    )?;
    store.delete_editor_buffer(workspace.project_id(), &request.resource)?;
    Ok(DirectWrite::Saved(DocumentVersion {
        fingerprint: written_fp.to_owned(),
        byte_len: encoded.len() as u64,
        modified_at,
    }))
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
    if has_recovery || opened_matches || disk_matches {
        let _ = store.persist_editor_buffer(workspace.project_id(), request, text_fp);
    }
}

fn effective_line_ending(content: &str, requested: &str) -> String {
    if !content.contains('\n') {
        "none".into()
    } else if matches!(requested, "mixed" | "none") {
        detect_line_ending(content).into()
    } else {
        requested.into()
    }
}

fn saved_clean_document(
    workspace: &Workspace,
    request: BufferSnapshotRequest,
    version: DocumentVersion,
    _text_fp: String,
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

fn direct_conflict(
    request: BufferSnapshotRequest,
    text_fp: String,
    disk: Option<DiskDocument>,
) -> EditorSaveResult {
    let encoding = disk
        .as_ref()
        .map(|d| d.encoding)
        .unwrap_or(request.encoding);
    let disk_ver = disk_version(disk.as_ref());
    let conflict = Some(if disk_ver.fingerprint == ABSENT_FINGERPRINT {
        deleted_conflict()
    } else {
        external_change_conflict()
    });
    let resource: ResourceRef = request.resource;
    let byte_len = request.content.len() as u64;
    EditorSaveResult {
        outcome: "conflict".into(),
        document: EditorDocument {
            resource,
            disk: disk_ver,
            base: DocumentVersion {
                fingerprint: request.base.fingerprint,
                byte_len: request.base.byte_len,
                modified_at: request.base.modified_at,
            },
            buffer: EditorBufferVersion {
                fingerprint: text_fp,
                byte_len,
                revision: request.revision,
                content: request.content,
            },
            line_ending: request.line_ending,
            encoding,
            dirty: true,
            conflict,
        },
    }
}
