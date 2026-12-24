use sage_acp_store::StoreError;
use sage_db::database::Database;

use super::TurnWorkspaceChanges;

pub fn publish_baseline_failure(
    database: &Database,
    session: &str,
    key: &str,
) -> Result<(), StoreError> {
    sage_acp_store::publish_baseline_failure(database, session, key, super::FAILED_BASELINE_JSON)
}

pub fn forget_unprepared(
    database: &Database,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    sage_acp_store::forget_unprepared(database, session, key)
}

pub fn load(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    sage_acp_store::load_workspace_changes(database, session, key, root_id)
}
