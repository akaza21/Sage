use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::contract::{SageProjectId, SageRootId};
use sage_core::error::{AppError, AppResult};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_project::{
    MAX_ROOTS_PER_PROJECT, ProjectRootAcquisitionError, ProjectRootAuthority, RootRecord,
};

pub trait ProjectRoots {
    fn project_id(&self) -> &SageProjectId;
    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError>;
}

pub fn active_project_id(connection: &Connection) -> AppResult<Option<String>> {
    Ok(connection
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .flatten())
}

pub fn root_records(connection: &Connection, project_id: &str) -> AppResult<Vec<RootRecord>> {
    let mut statement = connection
        .prepare(
            "SELECT id, project_id, absolute_path, ordinal
         FROM project_roots WHERE project_id = ?1
         ORDER BY ordinal LIMIT ?2",
        )
        .db()?;
    let roots = statement
        .query_map(params![project_id, MAX_ROOTS_PER_PROJECT + 1], |row| {
            Ok(RootRecord {
                id: row.get(0)?,
                project_id: row.get(1)?,
                absolute_path: sage_core::win32_path::simplified(Path::new(
                    &row.get::<_, String>(2)?,
                )),
                ordinal: row.get(3)?,
            })
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if roots.len() > MAX_ROOTS_PER_PROJECT as usize {
        return Err(AppError::ResourceLimit(format!(
            "project exceeds its {MAX_ROOTS_PER_PROJECT}-root limit"
        )));
    }
    Ok(roots)
}
