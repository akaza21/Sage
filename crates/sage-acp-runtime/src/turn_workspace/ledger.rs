use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{TurnWorkspaceChanges, WorkspaceMark};
use sage_acp_store::store::{
    StoreError,
    workspace_settle::{MAX_ACTIVE_BASELINES, MAX_PAYLOAD_BYTES, charge},
};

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
    remember_with_baseline_json(connection, session, key, root_id, root, baseline)
}

pub fn remember_pending(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
) -> Result<bool, StoreError> {
    remember_with_baseline_json(
        connection,
        session,
        key,
        root_id,
        root,
        Some(super::PENDING_BASELINE_JSON.to_owned()),
    )
}

fn remember_with_baseline_json(
    connection: &mut Connection,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    baseline: Option<String>,
) -> Result<bool, StoreError> {
    let transaction = connection.transaction()?;
    let exists: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2)", params![session,key], |row| row.get(0))?;
    if exists {
        return Ok(false);
    }
    let session_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1)",
        [session],
        |row| row.get(0),
    )?;
    if !session_exists {
        return Ok(false);
    }
    let active: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM acp_turn_workspace_changes WHERE result_json IS NULL",
        [],
        |row| row.get(0),
    )?;
    if active >= MAX_ACTIVE_BASELINES {
        return Err(StoreError::Capacity {
            resource: "workspaceBaselines",
            limit: MAX_ACTIVE_BASELINES as u64,
        });
    }
    let root = root
        .to_str()
        .ok_or(StoreError::Corrupt("workspace root encoding"))?;
    let overlaps: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM acp_turn_workspace_changes WHERE root_path=?1 AND result_json IS NULL)", [root], |row| row.get(0))?;
    transaction.execute("UPDATE acp_turn_workspace_changes SET ambiguous=1 WHERE root_path=?1 AND result_json IS NULL", [root])?;
    let baseline =
        baseline.filter(|json| json.len() + root.len() + root_id.len() <= MAX_PAYLOAD_BYTES / 2);
    let bytes = MAX_PAYLOAD_BYTES as i64;
    charge(&transaction, session, bytes)?;
    transaction.execute("INSERT INTO acp_turn_workspace_changes(project_id,session_id,client_intent_id,root_id,root_path,baseline_json,ambiguous,payload_bytes) SELECT project_id,?1,?2,?3,?4,?5,?6,?7 FROM agent_sessions WHERE id=?1", params![session,key,root_id,root,baseline,overlaps,bytes])?;
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(true)
}

pub fn publish_baseline(
    connection: &Connection,
    session: &str,
    key: &str,
    mark: Option<WorkspaceMark>,
) -> Result<(), StoreError> {
    let json = mark
        .and_then(|mark| serde_json::to_string(&mark).ok())
        .filter(|json| json.len() <= MAX_PAYLOAD_BYTES / 2);
    connection.execute(
        "UPDATE acp_turn_workspace_changes
         SET baseline_json = CASE
             WHEN ?3 IS NOT NULL AND EXISTS(
                 SELECT 1 FROM turns t
                 WHERE t.session_id=?1 AND t.client_intent_id=?2 AND (
                     t.terminal_at IS NOT NULL
                     OR EXISTS(
                         SELECT 1 FROM items i
                         WHERE i.session_id=t.session_id AND i.turn_id=t.id
                           AND i.kind IN ('toolCall','toolUpdateResult','fileChangeDiff','permissionRequest','collaboration')
                     )
                     OR EXISTS(
                         SELECT 1 FROM session_facts f
                         WHERE f.session_id=t.session_id AND f.turn_id=t.id
                           AND f.kind IN ('activityIngress','sessionActivity','permissionItem','requestState','permissionAnswers','browserOperation','browserOperationTerminal','browserOperationsCollapsed','agentEditDisposition')
                     )
                 )
             ) THEN ?4
             WHEN length(CAST(?3 AS BLOB))+length(CAST(root_path AS BLOB))+length(CAST(root_id AS BLOB))<=payload_bytes/2 THEN ?3
             ELSE NULL
         END
         WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL AND terminal_json IS NULL
           AND (baseline_json IS NULL OR baseline_json != ?4)",
        params![session, key, json, super::FAILED_BASELINE_JSON],
    )?;
    Ok(())
}

pub fn publish_baseline_failure(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<(), StoreError> {
    connection.execute("UPDATE acp_turn_workspace_changes SET baseline_json=?3 WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL AND terminal_json IS NULL", params![session,key,super::FAILED_BASELINE_JSON])?;
    Ok(())
}

pub fn forget_unprepared(
    connection: &Connection,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    let deleted = connection.execute("DELETE FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2 AND NOT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND client_intent_id=?2)", params![session,key])?;
    Ok(deleted > 0)
}

pub fn load(
    connection: &Connection,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    let json: Option<String> = connection.query_row("SELECT result_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2 AND root_id=?3 AND result_json IS NOT NULL", params![session,key,root_id], |row| row.get(0)).optional()?;
    json.map(|json| {
        serde_json::from_str(&json).map_err(|_| StoreError::Corrupt("workspace summary encoding"))
    })
    .transpose()
    .map(|changes| changes.unwrap_or_else(TurnWorkspaceChanges::untracked))
}
