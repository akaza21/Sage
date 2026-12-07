use std::path::Path;

use sage_acp_store::{
    StoreError, forget_unprepared as store_forget_unprepared, load_workspace_changes,
    publish_baseline_failure as store_publish_baseline_failure, publish_baseline_serialized,
    remember_serialized,
};
use sage_db::Connection;

use super::{TurnWorkspaceChanges, WorkspaceMark};

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;

pub fn remember(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    mark: Option<WorkspaceMark>,
) -> Result<bool, StoreError> {
    let baseline = mark.and_then(|mark| serde_json::to_string(&mark).ok());
    remember_serialized(connection, session, key, root_id, root, baseline)
}

pub fn remember_pending(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
) -> Result<bool, StoreError> {
    remember_serialized(
        connection,
        session,
        key,
        root_id,
        root,
        Some(super::PENDING_BASELINE_JSON.to_owned()),
    )
}

pub(crate) fn publish_baseline(
    connection: &Connection,
    session: &str,
    key: &str,
    mark: Option<WorkspaceMark>,
) -> Result<(), StoreError> {
    let baseline = mark.and_then(|mark| serde_json::to_string(&mark).ok());
    publish_baseline_serialized(
        connection,
        session,
        key,
        baseline,
        super::FAILED_BASELINE_JSON,
    )
}

pub fn publish_baseline_failure(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<(), StoreError> {
    store_publish_baseline_failure(connection, session, key, super::FAILED_BASELINE_JSON)
}

pub fn forget_unprepared(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    store_forget_unprepared(connection, session, key)
}

pub fn load(
    connection: &Connection,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    load_workspace_changes(connection, session, key, root_id)
}
