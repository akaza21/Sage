use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sage_core::limits::LIMITS;
use sage_db::database::Database;
use serde::{Deserialize, Serialize};
use std::path::Path;

use super::StoreError;

pub const MAX_ACTIVE_BASELINES: i64 = 64;
pub(crate) const MAX_PAYLOAD_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnWorkspaceOperation {
    Created,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkspaceChange {
    pub relative_path: String,
    pub operation: TurnWorkspaceOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkspaceChanges {
    pub tracked: bool,
    pub truncated: bool,
    pub changes: Vec<TurnWorkspaceChange>,
}

impl TurnWorkspaceChanges {
    pub fn incomplete() -> Self {
        Self {
            truncated: true,
            ..Self::untracked()
        }
    }

    pub fn untracked() -> Self {
        Self {
            tracked: false,
            truncated: false,
            changes: Vec::new(),
        }
    }
}

pub fn settle_terminal(transaction: &Transaction<'_>, session: &str) -> Result<(), StoreError> {
    let mut statement = transaction.prepare("SELECT w.client_intent_id,w.root_path,w.terminal_json,w.ambiguous,w.payload_bytes,w.root_id FROM acp_turn_workspace_changes w JOIN turns t ON t.session_id=w.session_id AND t.client_intent_id=w.client_intent_id WHERE w.session_id=?1 AND w.result_json IS NULL AND t.terminal_at IS NOT NULL LIMIT 65")?;
    let rows = statement
        .query_map([session], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.len() > MAX_ACTIVE_BASELINES as usize {
        return Err(StoreError::Corrupt("workspace baseline limit+1"));
    }
    for (key, root, terminal, ambiguous, old_bytes, root_id) in rows {
        let changes = if ambiguous {
            TurnWorkspaceChanges::untracked()
        } else {
            terminal
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_else(TurnWorkspaceChanges::incomplete)
        };
        let mut json = serde_json::to_string(&changes)
            .map_err(|_| StoreError::Corrupt("workspace summary encoding"))?;
        if json.len() + root.len() + root_id.len() > MAX_PAYLOAD_BYTES {
            json = serde_json::to_string(&TurnWorkspaceChanges::untracked())
                .map_err(|_| StoreError::Corrupt("workspace summary encoding"))?;
        }
        let bytes = (json.len() + root.len() + root_id.len()) as i64;
        charge(transaction, session, bytes - old_bytes)?;
        transaction.execute("UPDATE acp_turn_workspace_changes SET baseline_json=NULL,terminal_json=NULL,result_json=?3,payload_bytes=?4 WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL", params![session,key,json,bytes])?;
    }
    Ok(())
}

pub(crate) fn charge(connection: &Connection, session: &str, delta: i64) -> Result<(), StoreError> {
    if delta > 0 {
        let current: i64 = connection.query_row(
            "SELECT shared_payload_bytes FROM acp_store_usage WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        if current
            .checked_add(delta)
            .is_none_or(|next| next > LIMITS.durable.shared_payload_bytes_global as i64)
        {
            return Err(StoreError::Capacity {
                resource: "workspacePayload",
                limit: LIMITS.durable.shared_payload_bytes_global,
            });
        }
    }
    connection.execute("UPDATE acp_session_usage SET payload_bytes=payload_bytes+?2,revision=revision+1 WHERE session_id=?1", params![session,delta])?;
    connection.execute("UPDATE acp_project_usage SET payload_bytes=payload_bytes+?2,revision=revision+1 WHERE project_id=(SELECT project_id FROM agent_sessions WHERE id=?1)", params![session,delta])?;
    connection.execute("UPDATE acp_store_usage SET shared_payload_bytes=shared_payload_bytes+?1,revision=revision+1 WHERE singleton=1", [delta])?;
    Ok(())
}

pub fn invalidate_active(connection: &Connection) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE acp_turn_workspace_changes SET ambiguous=1 WHERE result_json IS NULL",
        [],
    )?;
    connection.execute("DELETE FROM acp_turn_workspace_changes WHERE result_json IS NULL AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=acp_turn_workspace_changes.session_id AND t.client_intent_id=acp_turn_workspace_changes.client_intent_id)", [])?;
    Ok(())
}

pub fn remember_serialized(
    database: &Database,
    admitted: bool,
    session: &str,
    key: &str,
    root_id: &str,
    root: &Path,
    baseline_json: Option<String>,
) -> Result<bool, StoreError> {
    let (mut w, mut p);
    let connection: &mut Connection = if admitted {
        w = database
            .write_connection()
            .map_err(|_| StoreError::Corrupt("workspace baseline storage"))?;
        &mut w
    } else {
        p = database.connection();
        &mut p
    };
    let transaction = connection.transaction()?;
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2)",
        params![session, key],
        |row| row.get(0),
    )?;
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
    let overlaps: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM acp_turn_workspace_changes WHERE root_path=?1 AND result_json IS NULL)",
        [root],
        |row| row.get(0),
    )?;
    transaction.execute(
        "UPDATE acp_turn_workspace_changes SET ambiguous=1 WHERE root_path=?1 AND result_json IS NULL",
        [root],
    )?;
    let baseline = baseline_json
        .filter(|json| json.len() + root.len() + root_id.len() <= MAX_PAYLOAD_BYTES / 2);
    let bytes = MAX_PAYLOAD_BYTES as i64;
    charge(&transaction, session, bytes)?;
    transaction.execute(
        "INSERT INTO acp_turn_workspace_changes(project_id,session_id,client_intent_id,root_id,root_path,baseline_json,ambiguous,payload_bytes) SELECT project_id,?1,?2,?3,?4,?5,?6,?7 FROM agent_sessions WHERE id=?1",
        params![session, key, root_id, root, baseline, overlaps, bytes],
    )?;
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(true)
}

pub fn publish_baseline_serialized(
    database: &Database,
    session: &str,
    key: &str,
    baseline_json: Option<String>,
    failed_baseline_json: &str,
) -> Result<(), StoreError> {
    let json = baseline_json.filter(|json| json.len() <= MAX_PAYLOAD_BYTES / 2);
    database.connection().execute(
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
        params![session, key, json, failed_baseline_json],
    )?;
    Ok(())
}

pub fn publish_baseline_failure(
    database: &Database,
    session: &str,
    key: &str,
    failed_baseline_json: &str,
) -> Result<(), StoreError> {
    database.connection().execute(
        "UPDATE acp_turn_workspace_changes SET baseline_json=?3 WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL AND terminal_json IS NULL",
        params![session, key, failed_baseline_json],
    )?;
    Ok(())
}

pub fn forget_unprepared(
    database: &Database,
    session: &str,
    key: &str,
) -> Result<bool, StoreError> {
    let deleted = database.connection().execute(
        "DELETE FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2 AND NOT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND client_intent_id=?2)",
        params![session, key],
    )?;
    Ok(deleted > 0)
}

pub fn load_workspace_changes(
    database: &Database,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    load_workspace_changes_in(&database.connection(), session, key, root_id)
}

pub(crate) fn load_workspace_changes_in(
    connection: &Connection,
    session: &str,
    key: &str,
    root_id: &str,
) -> Result<TurnWorkspaceChanges, StoreError> {
    let json: Option<String> = connection
        .query_row(
            "SELECT result_json FROM acp_turn_workspace_changes WHERE session_id=?1 AND client_intent_id=?2 AND root_id=?3 AND result_json IS NOT NULL",
            params![session, key, root_id],
            |row| row.get(0),
        )
        .optional()?;
    json.map(|json| {
        serde_json::from_str(&json).map_err(|_| StoreError::Corrupt("workspace summary encoding"))
    })
    .transpose()
    .map(|changes| changes.unwrap_or_else(TurnWorkspaceChanges::untracked))
}
