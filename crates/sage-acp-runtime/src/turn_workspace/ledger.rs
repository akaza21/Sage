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
        &mut database.connection(),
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
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("workspace baseline storage"))?;
    sage_acp_store::remember_serialized(
        &mut connection,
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
        &database.connection(),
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
    sage_acp_store::publish_baseline_failure(
        &database.connection(),
        session,
        key,
        super::FAILED_BASELINE_JSON,
    )
}

pub fn forget_unprepared(
    database: &Database,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    sage_acp_store::forget_unprepared(&database.connection(), session, key)
}

pub fn load(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    sage_acp_store::load_workspace_changes(&database.connection(), session, key, root_id)
}

pub fn turn_workspace_changes(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    turn_id: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    let connection = database.connection();
    let turn =
        sage_acp_store::terminal_visible_turn_intent(&connection, project_id, chat_id, turn_id)?;
    let Some((key, session)) = turn else {
        return Ok(TurnWorkspaceChanges::untracked());
    };
    let inputs = sage_acp_store::turn_edit_scope_inputs(
        &connection,
        project_id,
        chat_id,
        &session,
        turn_id,
    )?;
    Ok(match super::edit_scope::classify_edit_scope(inputs) {
        super::TurnUntrackedEditScope::None => TurnWorkspaceChanges {
            tracked: true,
            truncated: false,
            changes: Vec::new(),
        },
        super::TurnUntrackedEditScope::EditPaths(paths) => super::filter_touched_paths(
            sage_acp_store::load_workspace_changes(&connection, &session, &key, root_id)?,
            &paths,
        ),
        super::TurnUntrackedEditScope::WorkspaceDiff => {
            sage_acp_store::load_workspace_changes(&connection, &session, &key, root_id)?
        }
    })
}
