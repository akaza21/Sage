use rusqlite::Connection;
use sage_core::error::AppResult;

use super::{
    agent_file_writes, catalog_capabilities, chat_project_move_guard, child_thread_states,
    config_choices, delegation_and_limits, delegation_delivery, fork_rebind_identity_guard,
    imported_history, item_updated_index, notifications, operation_terminal_index,
    private_projects, session_capabilities, session_facts_turn_index, session_resume_link,
    session_scope, sign_in_evidence_indexes, title_provenance, title_source,
    turn_app_closed_reason, turn_undo_intent_indexes, turn_usage_limit_reset, workspace_changes,
};

pub(super) fn apply(connection: &mut Connection) -> AppResult<()> {
    workspace_changes::apply(connection)?;
    title_provenance::apply(connection)?;
    session_scope::apply(connection)?;
    notifications::apply(connection)?;
    config_choices::apply(connection)?;
    session_resume_link::apply(connection)?;
    title_source::apply(connection)?;
    session_facts_turn_index::apply(connection)?;
    operation_terminal_index::apply(connection)?;
    turn_undo_intent_indexes::apply(connection)?;
    imported_history::apply(connection)?;
    session_capabilities::apply(connection)?;
    child_thread_states::apply(connection)?;
    private_projects::apply(connection)?;
    sign_in_evidence_indexes::apply(connection)?;
    agent_file_writes::apply(connection)?;
    catalog_capabilities::apply(connection)?;
    turn_usage_limit_reset::apply(connection)?;
    delegation_and_limits::apply(connection)?;
    item_updated_index::apply(connection)?;
    turn_app_closed_reason::apply(connection)?;
    chat_project_move_guard::apply(connection)?;
    fork_rebind_identity_guard::apply(connection)?;
    delegation_delivery::apply(connection)
}
