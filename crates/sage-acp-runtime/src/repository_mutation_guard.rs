use std::future::Future;

use sage_acp_store::store::repository_pause::{
    RepositoryLeaseOutcome, acquire_repository_lease, clear_repository_lease,
    ensure_registered_roots_within_limit, mark_repository_lease_kept, registered_project_roots,
};
use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_db::database::Database;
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
                match clear_repository_lease(&connection, &self.id) {
                    Ok(()) => return,
                    Err(error) => {
                        tracing::error!(?error, attempt, "repository lease could not be cleared")
                    }
                }
            }
        }
        if let Err(error) = mark_repository_lease_kept(&connection, &self.id) {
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
    let snapshot = ensure_registered_roots_within_limit(
        registered_project_roots(&database.connection(), MAX_REGISTERED_ROOTS)?,
        operation.refused("the Project registry exceeds its safety limit."),
    )?;
    let classification = identity::classify(&target, &snapshot, deadline).await;
    let id = uuid::Uuid::new_v4().to_string();
    let mut connection = database.connection();
    match acquire_repository_lease(
        &mut connection,
        &id,
        MAX_REGISTERED_ROOTS,
        &classification.unrelated,
        &classification.unverified,
    )? {
        RepositoryLeaseOutcome::Acquired => Ok(Lease {
            database: database.clone(),
            id,
            kept: false,
        }),
        RepositoryLeaseOutcome::Busy => Err(AppError::InvalidRequest(operation.busy())),
        RepositoryLeaseOutcome::UnverifiedBusy(name) => {
            let name: String = name.chars().take(MAX_PROJECT_NAME_CHARS).collect();
            Err(AppError::InvalidRequest(operation.refused(&format!(
                "Sage couldn't verify the folder of project \"{name}\", where an agent is \
                 working. Reconnect or remove that folder, then retry."
            ))))
        }
        RepositoryLeaseOutcome::RegistryLimit => Err(AppError::ResourceLimit(
            operation.refused("the Project registry exceeds its safety limit."),
        )),
    }
}
