use rusqlite::{OptionalExtension, Transaction, TransactionBehavior::Immediate, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::{file_operations::TrashProjectResourceRequest, resource::ResourceRef};
use sage_project::RootRecord;
use sage_workspace::{Workspace, resource_trash::TRASH_NAME};

use super::resolve_active_root_workspace;
use crate::workbench::persistence::validate_layout;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashIntentRecord {
    pub project_id: String,
    pub project_generation: i64,
    pub transition_epoch: i64,
    pub root_id: String,
    pub source_relative_path: String,
    pub parent_relative_path: String,
    pub kind: String,
    pub root_identity: Vec<u8>,
    pub parent_identity: Vec<u8>,
    pub source_identity: Vec<u8>,
    pub identity_digest: String,
}

fn ensure_trash_resource_closed(
    transaction: &Transaction<'_>,
    project_id: &str,
    source: &ResourceRef,
) -> AppResult<()> {
    let tab_reference: bool = transaction
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM workbench_tabs
           WHERE project_id=?1 AND kind IN ('file','diff')
             AND json_extract(metadata_json,'$.resource.rootId')=?2
             AND (
               json_extract(metadata_json,'$.resource.relativePath')=?3 OR
               substr(json_extract(metadata_json,'$.resource.relativePath'),1,length(?3)+1)=?3||'/'
             )
         )",
            params![project_id, source.root_id, source.relative_path],
            |row| row.get(0),
        )
        .db()?;
    if tab_reference {
        return Err(AppError::InvalidRequest(format!(
            "close File and Diff tabs for the resource and its descendants before moving it to the {TRASH_NAME}"
        )));
    }
    let buffer_reference: bool = transaction
        .query_row(
            "SELECT EXISTS(
           SELECT 1 FROM editor_buffers
           WHERE project_id=?1 AND root_id=?2
             AND (relative_path=?3 OR substr(relative_path,1,length(?3)+1)=?3||'/')
         )",
            params![project_id, source.root_id, source.relative_path],
            |row| row.get(0),
        )
        .db()?;
    if buffer_reference {
        return Err(AppError::InvalidRequest(format!(
            "save or discard and close editor buffers for the resource and its descendants before moving it to the {TRASH_NAME}"
        )));
    }
    Ok(())
}

fn migrate_trash_selection(
    transaction: &Transaction<'_>,
    project_id: &str,
    source: &ResourceRef,
    parent: &ResourceRef,
) -> AppResult<()> {
    transaction
        .execute(
            "UPDATE project_layouts
         SET selected_relative_path=?4,updated_at=?5
         WHERE project_id=?1 AND selected_root_id=?2
           AND (selected_relative_path=?3 OR substr(selected_relative_path,1,length(?3)+1)=?3||'/')",
            params![
                project_id,
                source.root_id,
                source.relative_path,
                parent.relative_path,
                now_millis()
            ],
        )
        .db()?;
    Ok(())
}

fn delete_exact_trash_intent(transaction: &Transaction<'_>, digest: &str) -> AppResult<()> {
    let removed = transaction
        .execute(
            "DELETE FROM resource_trash_intents
         WHERE singleton=1 AND identity_digest=?1",
            [digest],
        )
        .db()?;
    if removed != 1 {
        return Err(AppError::InvalidRequest(format!(
            "pending {TRASH_NAME} intent changed before settlement"
        )));
    }
    Ok(())
}

pub fn persist_trash_intent(database: &Database, record: &TrashIntentRecord) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction_with_behavior(Immediate).db()?;
    let exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM resource_trash_intents WHERE singleton=1)",
            [],
            |row| row.get(0),
        )
        .db()?;
    if exists {
        return Err(AppError::InvalidRequest(format!(
            "another pending {TRASH_NAME} intent requires startup reconciliation"
        )));
    }
    transaction
        .execute(
            "INSERT INTO resource_trash_intents(
           singleton,project_id,project_generation,transition_epoch,root_id,
           source_relative_path,parent_relative_path,kind,root_identity,
           parent_identity,source_identity,identity_digest,created_at
         ) VALUES (1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                record.project_id,
                record.project_generation,
                record.transition_epoch,
                record.root_id,
                record.source_relative_path,
                record.parent_relative_path,
                record.kind,
                record.root_identity.as_slice(),
                record.parent_identity.as_slice(),
                record.source_identity.as_slice(),
                record.identity_digest,
                now_millis(),
            ],
        )
        .db()?;
    transaction.commit().db()?;
    Ok(())
}

pub fn clear_trash_intent(database: &Database, digest: &str) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction_with_behavior(Immediate).db()?;
    delete_exact_trash_intent(&transaction, digest)?;
    transaction.commit().db()?;
    Ok(())
}

pub fn load_trash_intent(database: &Database) -> AppResult<Option<TrashIntentRecord>> {
    let connection = database.connection();
    connection
        .query_row(
            "SELECT project_id,project_generation,transition_epoch,root_id,
                    source_relative_path,parent_relative_path,kind,root_identity,
                    parent_identity,source_identity,identity_digest
             FROM resource_trash_intents WHERE singleton=1",
            [],
            |row| {
                Ok(TrashIntentRecord {
                    project_id: row.get(0)?,
                    project_generation: row.get(1)?,
                    transition_epoch: row.get(2)?,
                    root_id: row.get(3)?,
                    source_relative_path: row.get(4)?,
                    parent_relative_path: row.get(5)?,
                    kind: row.get(6)?,
                    root_identity: row.get(7)?,
                    parent_identity: row.get(8)?,
                    source_identity: row.get(9)?,
                    identity_digest: row.get(10)?,
                })
            },
        )
        .optional()
        .db()
}

pub fn load_trash_root(
    database: &Database,
    project_id: &str,
    root_id: &str,
) -> AppResult<RootRecord> {
    database
        .connection()
        .query_row(
            "SELECT id,project_id,absolute_path,ordinal FROM project_roots
             WHERE id=?1 AND project_id=?2",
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
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("pending {TRASH_NAME} root is unavailable"))
        })
}

pub fn admit_trash_request(
    database: &Database,
    request: &TrashProjectResourceRequest,
    ensure_request_closed: impl FnOnce(&TrashProjectResourceRequest) -> AppResult<()>,
) -> AppResult<Workspace> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let workspace = resolve_active_root_workspace(
        &transaction,
        &request.project_id,
        &request.source.root_id,
        &format!("{TRASH_NAME} Project is not active"),
        &format!("{TRASH_NAME} root does not belong to the active Project"),
    )?;
    ensure_trash_resource_closed(&transaction, &request.project_id, &request.source)?;
    validate_layout(&transaction, &request.current_layout)?;
    ensure_request_closed(request)?;
    transaction.commit().db()?;
    Ok(workspace)
}

#[expect(
    clippy::too_many_arguments,
    reason = "trash commit settlement carries request, intent digest, confirmed path pair, and test hook"
)]
pub fn settle_trash_commit<A>(
    database: &Database,
    request: &TrashProjectResourceRequest,
    digest: &str,
    resource_confirmed: bool,
    source: &ResourceRef,
    parent: &ResourceRef,
    ensure_request_closed: impl FnOnce(&TrashProjectResourceRequest) -> AppResult<()>,
    after_trash: A,
) -> AppResult<()>
where
    A: FnOnce() -> AppResult<()>,
{
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let _workspace = resolve_active_root_workspace(
        &transaction,
        &request.project_id,
        &request.source.root_id,
        &format!("{TRASH_NAME} Project is not active"),
        &format!("{TRASH_NAME} root does not belong to the active Project"),
    )?;
    ensure_trash_resource_closed(&transaction, &request.project_id, &request.source)?;
    validate_layout(&transaction, &request.current_layout)?;
    ensure_request_closed(request)?;
    if resource_confirmed {
        migrate_trash_selection(&transaction, &request.project_id, source, parent)?;
    }
    after_trash()?;
    delete_exact_trash_intent(&transaction, digest)?;
    transaction.commit().db()?;
    Ok(())
}

pub fn settle_trash_recovery(
    database: &Database,
    project_id: &str,
    source: &ResourceRef,
    parent: &ResourceRef,
    digest: &str,
    confirmed_absent: bool,
) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction_with_behavior(Immediate).db()?;
    if confirmed_absent {
        migrate_trash_selection(&transaction, project_id, source, parent)?;
    }
    delete_exact_trash_intent(&transaction, digest)?;
    transaction.commit().db()?;
    Ok(())
}
