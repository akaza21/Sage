use std::path::Path;

use sage_acp_store::StoreError;
use sage_db::database::Database;

use super::{TurnWorkspaceChanges, WorkspaceMark};

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;

pub(crate) fn baseline_json(mark: Option<WorkspaceMark>) -> Option<String> {
    mark.and_then(|mark| serde_json::to_string(&mark).ok())
}

pub fn remember(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    mark: Option<WorkspaceMark>,
) -> Result<bool, StoreError> {
    sage_acp_store::remember_serialized(
        database,
        false,
        session,
        key,
        root_id,
        root,
        baseline_json(mark),
    )
}

pub fn remember_pending(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
) -> Result<bool, StoreError> {
    sage_acp_store::remember_serialized(
        database,
        true,
        session,
        key,
        root_id,
        root,
        Some(super::PENDING_BASELINE_JSON.to_owned()),
    )
}

pub(crate) fn publish_baseline(
    database: &Database,
    session: &str,
    key: &str,
    mark: Option<WorkspaceMark>,
) -> Result<(), StoreError> {
    sage_acp_store::publish_baseline_serialized(
        database,
        session,
        key,
        baseline_json(mark),
        super::FAILED_BASELINE_JSON,
    )
}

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

pub fn turn_workspace_changes(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    turn_id: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    let loaded = sage_acp_store::load_turn_workspace_context(
        database,
        project_id,
        chat_id,
        turn_id,
        root_id,
        |inputs| match super::edit_scope::classify_edit_scope(inputs) {
            super::TurnUntrackedEditScope::None => None,
            scope => Some(scope),
        },
        |changes, scope| match scope {
            super::TurnUntrackedEditScope::EditPaths(paths) => {
                super::filter_touched_paths(changes, &paths)
            }
            super::TurnUntrackedEditScope::WorkspaceDiff | super::TurnUntrackedEditScope::None => {
                changes
            }
        },
    )?;
    Ok(loaded.unwrap_or_else(TurnWorkspaceChanges::untracked))
}
