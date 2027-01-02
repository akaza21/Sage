use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferSnapshotRequest, DocumentVersion, EditorBufferVersion, EditorDocument, EditorSaveResult,
    TextEncoding,
};
use sage_workspace::Workspace;

use crate::{
    content::{
        SaveFormatOptions, canonicalize_editor_content_checked, effective_line_ending,
        encode_materialized, fingerprint, materialize_content, reject_unsupported_content,
        validate_line_ending,
    },
    filesystem::{
        DiskFileStat, HeldParent, PreSwapCheck, cleanup_stale_file_temps, is_not_found,
        split_contract_path, temporary_contract_path,
    },
    persistence::EditorPersistence,
    projection::{ABSENT_FINGERPRINT, direct_conflict},
    resource::{normalized_resource, note_opened},
    save_direct_create::{DirectWrite, STALE_TEMP_AGE, create_direct_bytes, persist_on_failure},
};

/// Outcome of a direct save including whether formatting or line-ending
/// canonicalization transformed the submitted text.
#[derive(Debug, Clone)]
pub struct DirectSaveOutcome {
    pub result: EditorSaveResult,
    pub stat: Option<DiskFileStat>,
    pub content_transformed: bool,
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

/// Applies `format` without unnecessary clones, saves directly to disk using a
/// single UTF-8 digest pass, and reports whether the text was transformed.
pub fn save_direct_checked_with_stat(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: BufferSnapshotRequest,
    format: SaveFormatOptions,
) -> AppResult<DirectSaveOutcome> {
    save_direct_inner(store, workspace, request, format, || {})
}

#[doc(hidden)]
pub fn save_direct_with_before_swap_hook(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    request: BufferSnapshotRequest,
    before_swap: impl FnOnce(),
) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
    let outcome = save_direct_inner(
        store,
        workspace,
        request,
        SaveFormatOptions::default(),
        before_swap,
    )?;
    Ok((outcome.result, outcome.stat))
}

fn save_direct_inner(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    mut request: BufferSnapshotRequest,
    format: SaveFormatOptions,
    before_swap: impl FnOnce(),
) -> AppResult<DirectSaveOutcome> {
    if request.revision == 0 {
        return Err(AppError::InvalidRequest(
            "buffer revision must be greater than zero".into(),
        ));
    }
    validate_line_ending(&request.line_ending)?;
    request.resource = normalized_resource(workspace, &request.resource)?;
    let (formatted, format_changed) = format.format_owned(std::mem::take(&mut request.content));
    let (canonical, canonical_changed) =
        canonicalize_editor_content_checked(formatted, &request.line_ending);
    request.content = canonical;
    let content_transformed = format_changed || canonical_changed;
    reject_unsupported_content(&request.content)?;

    let (text_fp, outcome) = {
        let materialized = materialize_content(&request.content, &request.line_ending);
        let encoded = match encode_materialized(&materialized, request.encoding) {
            Ok(encoded) => encoded,
            Err(error) => {
                let materialized_fp = fingerprint(materialized.as_bytes());
                drop(materialized);
                persist_on_failure(store, workspace, &request, &materialized_fp);
                return Err(error);
            }
        };
        let written_fp = fingerprint(&encoded);
        let text_fp = if request.encoding == TextEncoding::Utf8 {
            written_fp.clone()
        } else {
            fingerprint(materialized.as_bytes())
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

    let (result, stat) = match outcome {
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
    };
    Ok(DirectSaveOutcome {
        result,
        stat,
        content_transformed,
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
    match parent.replace_unless_changed(
        workspace,
        parent_path,
        (temp_name, file_name),
        &request.base.fingerprint,
    ) {
        Ok(None) => {}
        Ok(Some(conflict)) => {
            let _ = parent.remove(temp_name);
            return Ok(DirectWrite::Conflict(Some(conflict)));
        }
        Err(error) if is_not_found(&error) => {
            let _ = parent.remove(temp_name);
            return Ok(DirectWrite::Conflict(None));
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
