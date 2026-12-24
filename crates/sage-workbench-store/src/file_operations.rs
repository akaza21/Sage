pub(crate) mod trash;

use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_project::RootRecord;
use sage_workspace::Workspace;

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
