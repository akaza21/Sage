use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::{database::Database, error::SqliteResultExt};

const ACTIVE_TURN_STATES: &str = "'queued','sending','running','waitingModel','waitingTool',\
     'waitingApproval','waitingUser','cancelling'";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryLeaseOutcome {
    Acquired,
    Busy,
    UnverifiedBusy(String),
    RegistryLimit,
}

pub fn registered_project_roots(
    database: &Database,
    max_registered_roots: i64,
) -> AppResult<Option<Vec<(String, String)>>> {
    registered_project_roots_in(&database.connection(), max_registered_roots)
}

fn registered_project_roots_in(
    connection: &Connection,
    max_registered_roots: i64,
) -> AppResult<Option<Vec<(String, String)>>> {
    let mut statement = connection
        .prepare("SELECT project_id,absolute_path FROM project_roots LIMIT ?1")
        .db()?;
    let roots = statement
        .query_map([max_registered_roots + 1], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .db()?
        .collect::<Result<Vec<(String, String)>, _>>()
        .db()?;
    if roots.len() as i64 > max_registered_roots {
        return Ok(None);
    }
    Ok(Some(roots))
}

pub fn clear_repository_lease(database: &Database, lease_id: &str) -> AppResult<()> {
    database
        .connection()
        .execute(
            "DELETE FROM temp.repository_leases WHERE lease_id=?1",
            [lease_id],
        )
        .db()
        .map(|_| ())
}

pub fn mark_repository_lease_kept(database: &Database, lease_id: &str) -> AppResult<()> {
    database
        .connection()
        .execute(
            "UPDATE temp.repository_leases SET kept=1 WHERE lease_id=?1",
            [lease_id],
        )
        .db()
        .map(|_| ())
}

pub fn acquire_repository_lease(
    database: &Database,
    lease_id: &str,
    max_registered_roots: i64,
    unrelated: &BTreeMap<String, Vec<String>>,
    unverified: &[String],
) -> AppResult<RepositoryLeaseOutcome> {
    let mut connection = database.connection();
    let transaction = connection.transaction().db()?;
    let Some(roots) = registered_project_roots_in(&transaction, max_registered_roots)? else {
        return Ok(RepositoryLeaseOutcome::RegistryLimit);
    };
    let mut current = BTreeMap::<String, Vec<String>>::new();
    for (project, folder) in roots {
        current.entry(project).or_default().push(folder);
    }
    let leased: Vec<&String> = current
        .iter_mut()
        .filter_map(|(project, folders)| {
            folders.sort();
            (unrelated.get(project) != Some(&*folders)).then_some(project)
        })
        .collect();
    let mut busy = transaction
        .prepare(&format!(
            "SELECT DISTINCT t.project_id,p.name FROM turns t JOIN projects p ON p.id=t.project_id
             WHERE t.state IN ({ACTIVE_TURN_STATES})"
        ))
        .db()?;
    let mut rows = busy.query([]).db()?;
    let mut unverified_busy = None;
    while let Some(row) = rows.next().db()? {
        let project: String = row.get(0).db()?;
        if !leased.contains(&&project) {
            continue;
        }
        if !unverified.contains(&project) {
            return Ok(RepositoryLeaseOutcome::Busy);
        }
        unverified_busy.get_or_insert(row.get::<_, String>(1).db()?);
    }
    drop(rows);
    drop(busy);
    if let Some(name) = unverified_busy {
        return Ok(RepositoryLeaseOutcome::UnverifiedBusy(name));
    }
    transaction
        .execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS repository_leases(
               lease_id TEXT NOT NULL,
               project_id TEXT NOT NULL,
               kept INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY (lease_id, project_id))",
        )
        .db()?;
    for project in leased {
        transaction
            .execute(
                "INSERT INTO temp.repository_leases(lease_id,project_id) VALUES(?1,?2)",
                params![lease_id, project],
            )
            .db()?;
    }
    transaction.commit().db()?;
    Ok(RepositoryLeaseOutcome::Acquired)
}

pub const TURN_BLOCKED: &str =
    "Can't start a turn while Sage is changing files in this repository.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryPause {
    ChangingFiles,
    UntilRestart,
}

impl RepositoryPause {
    pub fn message(self) -> &'static str {
        match self {
            Self::ChangingFiles => TURN_BLOCKED,
            Self::UntilRestart => {
                "Can't start a turn while Sage is changing files in this repository. Agent turns in this repository stay paused until Sage restarts."
            }
        }
    }
}

impl std::fmt::Display for RepositoryPause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

pub fn project_pause(
    connection: &rusqlite::Connection,
    project_id: &str,
) -> rusqlite::Result<Option<RepositoryPause>> {
    let table: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM temp.sqlite_master
             WHERE type='table' AND name='repository_leases'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if table.is_none() {
        return Ok(None);
    }
    connection.query_row(
        "SELECT MAX(kept) FROM temp.repository_leases WHERE project_id=?1",
        [project_id],
        |row| {
            Ok(row.get::<_, Option<bool>>(0)?.map(|kept| {
                if kept {
                    RepositoryPause::UntilRestart
                } else {
                    RepositoryPause::ChangingFiles
                }
            }))
        },
    )
}
