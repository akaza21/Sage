use std::future::Future;

use rusqlite::params;
use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_workspace::Workspace;

use sage_project::{MAX_PROJECTS, MAX_ROOTS_PER_PROJECT};

mod identity;

#[cfg(any(test, feature = "test-support"))]
pub use sage_acp_store::store::repository_pause::TURN_BLOCKED;
pub use sage_acp_store::store::repository_pause::{RepositoryPause, project_pause};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepositoryOperation(&'static str);

impl RepositoryOperation {
    pub const SWITCH_BRANCHES: Self = Self("switch branches");

    pub fn busy(self) -> String {
        format!(
            "Can't {} while an agent is working in this repository.",
            self.0
        )
    }

    fn refused(self, reason: &str) -> String {
        format!("Can't {}: {reason}", self.0)
    }
}

pub const LEASE_KEPT: &str = "Agent turns in this repository stay paused until Sage restarts.";

const MAX_REGISTERED_ROOTS: i64 = MAX_PROJECTS * MAX_ROOTS_PER_PROJECT;
const MAX_PROJECT_NAME_CHARS: usize = 80;
const ACTIVE_TURN_STATES: &str = "'queued','sending','running','waitingModel','waitingTool',\
     'waitingApproval','waitingUser','cancelling'";

pub async fn with_idle_repository<T, F, Fut>(
    database: &Database,
    workspace: &Workspace,
    operation: RepositoryOperation,
    op: F,
) -> AppResult<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<T>>,
{
    let mut lease = acquire(database, workspace, operation).await?;
    let result = op().await;
    if let Err(AppError::GitContainment {
        state: GitContainmentState::PotentiallyRunning,
        ..
    }) = &result
    {
        lease.kept = true;
    }
    drop(lease);
    result
}

struct Lease {
    database: Database,
    id: String,
    kept: bool,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let connection = self.database.connection();
        if self.kept {
            tracing::warn!("repository lease kept until restart: Git may still be running");
        } else {
            for attempt in 0..2 {
                match connection.execute(
                    "DELETE FROM temp.repository_leases WHERE lease_id=?1",
                    [&self.id],
                ) {
                    Ok(_) => return,
                    Err(error) => {
                        tracing::error!(?error, attempt, "repository lease could not be cleared")
                    }
                }
            }
        }
        if let Err(error) = connection.execute(
            "UPDATE temp.repository_leases SET kept=1 WHERE lease_id=?1",
            [&self.id],
        ) {
            tracing::error!(
                ?error,
                "repository lease restart hint could not be recorded"
            );
        }
    }
}

async fn acquire(
    database: &Database,
    workspace: &Workspace,
    operation: RepositoryOperation,
) -> AppResult<Lease> {
    let deadline = tokio::time::Instant::now() + identity::TOTAL_PROBE_TIMEOUT;
    let target = identity::identify_bounded(workspace.root(), deadline)
        .await
        .ok_or_else(|| {
            AppError::InvalidRequest(
                operation.refused("Sage couldn't reach the repository folder."),
            )
        })?;
    let snapshot = registered_roots(&database.connection(), operation)?;
    let classification = identity::classify(&target, &snapshot, deadline).await;
    let id = uuid::Uuid::new_v4().to_string();
    let mut connection = database.connection();
    let transaction = connection.transaction().db()?;
    let mut current = std::collections::BTreeMap::<String, Vec<String>>::new();
    for (project, folder) in registered_roots(&transaction, operation)? {
        current.entry(project).or_default().push(folder);
    }
    let leased: Vec<&String> = current
        .iter_mut()
        .filter_map(|(project, folders)| {
            folders.sort();
            (classification.unrelated.get(project) != Some(&*folders)).then_some(project)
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
        if !classification.unverified.contains(&project) {
            return Err(AppError::InvalidRequest(operation.busy()));
        }
        unverified_busy.get_or_insert(row.get::<_, String>(1).db()?);
    }
    drop(rows);
    drop(busy);
    if let Some(name) = unverified_busy {
        let name: String = name.chars().take(MAX_PROJECT_NAME_CHARS).collect();
        return Err(AppError::InvalidRequest(operation.refused(&format!(
            "Sage couldn't verify the folder of project \"{name}\", where an agent is \
             working. Reconnect or remove that folder, then retry."
        ))));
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
                params![id, project],
            )
            .db()?;
    }
    transaction.commit().db()?;
    Ok(Lease {
        database: database.clone(),
        id,
        kept: false,
    })
}

fn registered_roots(
    connection: &rusqlite::Connection,
    operation: RepositoryOperation,
) -> AppResult<Vec<(String, String)>> {
    let mut statement = connection
        .prepare("SELECT project_id,absolute_path FROM project_roots LIMIT ?1")
        .db()?;
    let roots = statement
        .query_map([MAX_REGISTERED_ROOTS + 1], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .db()?
        .collect::<Result<Vec<(String, String)>, _>>()
        .db()?;
    if roots.len() as i64 > MAX_REGISTERED_ROOTS {
        return Err(AppError::ResourceLimit(
            operation.refused("the Project registry exceeds its safety limit."),
        ));
    }
    Ok(roots)
}
