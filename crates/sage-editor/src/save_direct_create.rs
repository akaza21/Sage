//! New-file direct creation and failure-recovery helpers split from `save_direct.rs`.

use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferSnapshotRequest, DocumentVersion};
use sage_workspace::{Workspace, file_create::admit_created_path};

use crate::{
    filesystem::{
        DiskDocument, DiskFileStat, HeldParent, cleanup_stale_file_temps,
        read_disk_document_if_present, split_contract_path, temporary_contract_path,
    },
    persistence::EditorPersistence,
    projection::ABSENT_FINGERPRINT,
    resource::opened_at,
    save::{ensure_folders, remove_folders},
};

pub(super) const STALE_TEMP_AGE: Duration = Duration::from_secs(60);

pub(super) enum DirectWrite {
    Saved(DocumentVersion, Option<DiskFileStat>),
    Unchanged(DocumentVersion, Option<DiskFileStat>),
    Conflict(Option<DiskDocument>),
}

pub(super) fn persist_on_failure(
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

pub(super) fn create_direct_bytes(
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
