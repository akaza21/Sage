pub(crate) mod trash;

use std::sync::Arc;

use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::{file_operations::RenameProjectFileRequest, resource::ResourceRef};
use sage_project::RootRecord;
use sage_workspace::{
    Workspace,
    file_rename::{FileRenameCommit, FileRenameMarker},
};

use crate::workbench::persistence::validate_layout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRenameKind {
    File = 0,
    Folder = 1,
}

pub(crate) fn resolve_active_root_workspace(
    transaction: &Transaction<'_>,
    project_id: &str,
    root_id: &str,
    inactive_error: &str,
    foreign_root_error: &str,
) -> AppResult<Workspace> {
    let active = transaction
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton=1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .db()?
        .flatten();
    if active.as_deref() != Some(project_id) {
        return Err(AppError::InvalidRequest(inactive_error.into()));
    }
    let root = transaction
        .query_row(
            "SELECT id,project_id,absolute_path,ordinal
             FROM project_roots WHERE id=?1 AND project_id=?2",
            params![root_id, project_id],
            |row| {
                Ok(RootRecord {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    absolute_path: row.get::<_, String>(2)?.into(),
                    ordinal: row.get(3)?,
                })
            },
        )
        .optional()
        .db()?
        .ok_or_else(|| AppError::InvalidRequest(foreign_root_error.into()))?;
    Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path)
}

fn ensure_rename_resources_closed(
    transaction: &Transaction<'_>,
    project_id: &str,
    source: &ResourceRef,
    target: &ResourceRef,
    kind: FileRenameKind,
) -> AppResult<()> {
    let tab_reference: bool = transaction
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM workbench_tabs
           WHERE project_id=?1 AND kind IN ('file','diff')
             AND json_extract(metadata_json,'$.resource.rootId')=?2
             AND (
               json_extract(metadata_json,'$.resource.relativePath') IN (?3,?4)
               OR (
                 ?5=1
                 AND substr(json_extract(metadata_json,'$.resource.relativePath'),1,length(?3)+1)=?3 || '/'
               )
             )
         )",
            params![
                project_id,
                source.root_id,
                source.relative_path,
                target.relative_path,
                (kind as u8)
            ],
            |row| row.get(0),
        )
        .db()?;
    if tab_reference {
        return Err(AppError::InvalidRequest(
            "close File and Diff tabs for the source and target before renaming".into(),
        ));
    }
    let buffer_reference: bool = transaction
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM editor_buffers
           WHERE project_id=?1 AND root_id=?2
             AND (
               relative_path IN (?3,?4)
               OR (?5=1 AND substr(relative_path,1,length(?3)+1)=?3 || '/')
             )
         )",
            params![
                project_id,
                source.root_id,
                source.relative_path,
                target.relative_path,
                (kind as u8)
            ],
            |row| row.get(0),
        )
        .db()?;
    if buffer_reference {
        return Err(AppError::InvalidRequest(
            "discard or save and close the source and target editor buffer before renaming".into(),
        ));
    }
    Ok(())
}

fn ensure_rename_request_closed(
    request: &RenameProjectFileRequest,
    target: &ResourceRef,
    kind: FileRenameKind,
) -> AppResult<()> {
    let has_reference = request.current_layout.tabs.iter().any(|tab| {
        matches!(tab.kind.as_str(), "file" | "diff")
            && tab.resource.as_ref().is_some_and(|resource| {
                resource == &request.source
                    || resource == target
                    || (matches!(kind, FileRenameKind::Folder)
                        && resource.root_id == request.source.root_id
                        && resource
                            .relative_path
                            .strip_prefix(&request.source.relative_path)
                            .is_some_and(|suffix| suffix.starts_with('/')))
            })
    });
    if has_reference {
        return Err(AppError::InvalidRequest(
            "close File and Diff tabs for the source and target before renaming".into(),
        ));
    }
    Ok(())
}

fn migrate_rename_selection(
    transaction: &Transaction<'_>,
    project_id: &str,
    source: &ResourceRef,
    target: &ResourceRef,
) -> AppResult<()> {
    transaction
        .execute(
            "UPDATE project_layouts
         SET selected_relative_path=?4,updated_at=?5
         WHERE project_id=?1 AND selected_root_id=?2 AND selected_relative_path=?3",
            params![
                project_id,
                source.root_id,
                source.relative_path,
                target.relative_path,
                now_millis()
            ],
        )
        .db()?;
    Ok(())
}

pub fn execute_file_rename_blocking<F>(
    database: &Database,
    request: &RenameProjectFileRequest,
    kind: FileRenameKind,
    marker: Arc<FileRenameMarker>,
    after_rename: F,
) -> AppResult<FileRenameCommit>
where
    F: FnOnce() -> AppResult<()>,
{
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let workspace = resolve_active_root_workspace(
        &transaction,
        &request.project_id,
        &request.source.root_id,
        "file rename Project is not active",
        "file rename root does not belong to the active Project",
    )?;
    let target = workspace.rename_file_target(&request.source, &request.basename)?;
    ensure_rename_resources_closed(
        &transaction,
        &request.project_id,
        &request.source,
        &target,
        kind,
    )?;
    validate_layout(&transaction, &request.current_layout)?;
    ensure_rename_request_closed(request, &target, kind)?;
    let commit = match kind {
        FileRenameKind::File => {
            workspace.rename_file_observed(&request.source, &request.basename, marker)?
        }
        FileRenameKind::Folder => {
            workspace.rename_empty_folder_unavailable(&request.source, &request.basename)?
        }
    };
    if commit.resource_confirmed {
        migrate_rename_selection(
            &transaction,
            &request.project_id,
            &commit.source,
            &commit.target,
        )?;
    }
    after_rename()?;
    transaction.commit().db()?;
    Ok(commit)
}

pub fn recover_file_rename_effect_unknown(
    database: &Database,
    request: &RenameProjectFileRequest,
    kind: FileRenameKind,
    marker: &FileRenameMarker,
) -> AppResult<FileRenameCommit> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let workspace = resolve_active_root_workspace(
        &transaction,
        &request.project_id,
        &request.source.root_id,
        "file rename Project is not active",
        "file rename root does not belong to the active Project",
    )?;
    let target = workspace.rename_file_target(&request.source, &request.basename)?;
    ensure_rename_resources_closed(
        &transaction,
        &request.project_id,
        &request.source,
        &target,
        kind,
    )?;
    validate_layout(&transaction, &request.current_layout)?;
    ensure_rename_request_closed(request, &target, kind)?;
    let commit = match kind {
        FileRenameKind::File => {
            workspace.confirm_renamed_file(&request.source, &request.basename, marker)?
        }
        FileRenameKind::Folder => {
            return Err(AppError::InvalidRequest(
                "folder rename recovery authority is unavailable".into(),
            ));
        }
    };
    if commit.resource_confirmed {
        migrate_rename_selection(
            &transaction,
            &request.project_id,
            &commit.source,
            &commit.target,
        )?;
    }
    transaction.commit().db()?;
    Ok(commit)
}
