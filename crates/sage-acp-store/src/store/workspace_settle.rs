use rusqlite::{Connection, Transaction, params};
use sage_core::limits::LIMITS;
use serde::{Deserialize, Serialize};

use super::StoreError;

const MAX_ACTIVE_BASELINES: i64 = 64;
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
