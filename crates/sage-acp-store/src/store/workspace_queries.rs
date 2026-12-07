use rusqlite::{Connection, params};

use super::StoreError;

pub struct PendingWorkspaceCaptureRow {
    pub client_intent_id: String,
    pub root_path: String,
    pub baseline_json: Option<String>,
    pub ambiguous: bool,
}

pub struct TurnEditScopeInputs {
    pub has_structured_diff: bool,
    pub tool_rows: Vec<(String, String, String, String)>,
}

pub fn turn_edit_scope_inputs(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnEditScopeInputs, StoreError> {
    Ok(TurnEditScopeInputs {
        has_structured_diff: turn_has_structured_diff(
            connection, project_id, chat_id, session_id, turn_id,
        )?,
        tool_rows: turn_tool_edit_rows(connection, project_id, chat_id, session_id, turn_id)?,
    })
}

pub fn turn_has_structured_diff(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM items d
            WHERE d.project_id=?1 AND d.chat_id=?2 AND d.session_id=?3 AND d.turn_id=?4
              AND d.kind = 'fileChangeDiff'
        )",
        params![project_id, chat_id, session_id, turn_id],
        |row| row.get(0),
    )?)
}

pub fn turn_tool_edit_rows(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<Vec<(String, String, String, String)>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT
            COALESCE(
                json_extract(i.payload_json, '$.payload.category'),
                json_extract(i.payload_json, '$.category'),
                'other'
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.inputSummary'),
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.payload.presentation.summary'),
                json_extract(i.payload_json, '$.payload.title'),
                json_extract(i.payload_json, '$.inputSummary'),
                json_extract(i.payload_json, '$.label'),
                json_extract(i.payload_json, '$.title'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.label'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.path'),
                json_extract(i.payload_json, '$.payload.filePath'),
                json_extract(i.payload_json, '$.payload.targetPath'),
                json_extract(i.payload_json, '$.path'),
                ''
            )
         FROM items i
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id=?3 AND i.turn_id=?4
           AND i.kind IN ('toolCall', 'toolUpdateResult')
           AND COALESCE(i.tool_state, '') NOT IN ('declined', 'cancelled')",
    )?;
    let rows = statement
        .query_map(params![project_id, chat_id, session_id, turn_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn has_active_turn_for_capture(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    epoch: u64,
    turn: Option<&str>,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND runtime_epoch=?4 AND (?5 IS NULL OR id=?5) AND terminal_at IS NULL)",
        params![project, chat, session, epoch as i64, turn],
        |row| row.get(0),
    )?)
}

pub fn turn_has_tool_items(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    turn_id: &str,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM items WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND kind IN ('toolCall', 'toolUpdateResult', 'fileChangeDiff'))",
        params![project, chat, session, turn_id],
        |row| row.get(0),
    )?)
}

pub fn pending_workspace_captures(
    connection: &Connection,
    session: &str,
) -> Result<Vec<PendingWorkspaceCaptureRow>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT w.client_intent_id,w.root_path,w.baseline_json,w.ambiguous FROM acp_turn_workspace_changes w JOIN turns t ON t.session_id=w.session_id AND t.client_intent_id=w.client_intent_id WHERE w.session_id=?1 AND w.result_json IS NULL AND t.terminal_at IS NULL LIMIT 2",
    )?;
    let rows = statement
        .query_map([session], |row| {
            Ok(PendingWorkspaceCaptureRow {
                client_intent_id: row.get(0)?,
                root_path: row.get(1)?,
                baseline_json: row.get(2)?,
                ambiguous: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.len() > 1 {
        return Err(StoreError::Corrupt("multiple active workspace captures"));
    }
    Ok(rows)
}

pub fn save_terminal_workspace_json(
    connection: &Connection,
    session: &str,
    key: &str,
    json: &str,
    untracked: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE acp_turn_workspace_changes SET terminal_json=CASE WHEN length(CAST(?3 AS BLOB))+length(CAST(root_path AS BLOB))+length(CAST(root_id AS BLOB))+coalesce(length(CAST(baseline_json AS BLOB)),0)<=payload_bytes THEN ?3 WHEN length(CAST(?4 AS BLOB))+length(CAST(root_path AS BLOB))+length(CAST(root_id AS BLOB))+coalesce(length(CAST(baseline_json AS BLOB)),0)<=payload_bytes THEN ?4 ELSE NULL END WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL",
        params![session, key, json, untracked],
    )?;
    Ok(())
}

pub fn discard_terminal_workspace_staging(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    epoch: u64,
    turn: Option<&str>,
) {
    let _ = connection.execute(
        "UPDATE acp_turn_workspace_changes SET terminal_json=NULL WHERE session_id=?3 AND result_json IS NULL AND terminal_json IS NOT NULL AND EXISTS(SELECT 1 FROM turns t WHERE t.session_id=acp_turn_workspace_changes.session_id AND t.client_intent_id=acp_turn_workspace_changes.client_intent_id AND t.project_id=?1 AND t.chat_id=?2 AND t.runtime_epoch=?4 AND (?5 IS NULL OR t.id=?5) AND t.terminal_at IS NULL)",
        params![project, chat, session, epoch as i64, turn],
    );
}
