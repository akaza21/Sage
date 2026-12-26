//! Why a store mutation was refused or failed. Callers map each variant to
//! their own outcome (an IPC error, a declined harness turn, recovery).

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{reason}")]
    RewindUnavailable { reason: &'static str },
    #[error("database operation failed")]
    Database(#[from] rusqlite::Error),
    #[error("durable history capacity reached for {resource}; existing history is preserved")]
    Capacity { resource: &'static str, limit: u64 },
    #[error("stale or foreign {0} intent")]
    Conflict(&'static str),
    #[error("invalid durable transition for {0}")]
    InvalidTransition(&'static str),
    #[error("conflicting terminal update for {0}")]
    TerminalConflict(&'static str),
    #[error("durable data is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("normalized payload exceeds the frozen limit")]
    PayloadTooLarge,
    #[error("journal transaction shape is unsupported")]
    BatchShape,
    #[error("SQLite commit outcome is unknown; authoritative bootstrap is required")]
    CommitUnknown,
    #[error("a monotonic SQLite counter is exhausted")]
    CounterExhausted,
    /// Sage holds a repository lease (a branch switch) over this Project.
    #[error("{0}")]
    RepositoryBusy(super::repository_pause::RepositoryPause),
}

impl StoreError {
    pub fn sqlite_failure_details(&self) -> Option<(String, String, &str)> {
        match self {
            Self::Database(rusqlite::Error::SqliteFailure(sqlite, message)) => Some((
                format!("{:?}", sqlite.code),
                sqlite.extended_code.to_string(),
                message.as_deref().unwrap_or("none"),
            )),
            _ => None,
        }
    }
}

pub(crate) fn check_add(
    current: i64,
    added: i64,
    limit: u64,
    resource: &'static str,
) -> Result<(), StoreError> {
    if current < 0
        || added < 0
        || current
            .checked_add(added)
            .is_none_or(|next| next > limit as i64)
    {
        Err(StoreError::Capacity { resource, limit })
    } else {
        Ok(())
    }
}

pub(crate) fn ensure_one(changed: usize, resource: &'static str) -> Result<(), StoreError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(StoreError::Corrupt(resource))
    }
}

pub(crate) fn require(met: bool, resource: &'static str) -> Result<(), StoreError> {
    met.then_some(()).ok_or(StoreError::Conflict(resource))
}

pub(crate) fn at_most_one<T>(
    mut matches: Vec<T>,
    resource: &'static str,
) -> Result<Option<T>, StoreError> {
    require(matches.len() < 2, resource)?;
    Ok(matches.pop())
}
