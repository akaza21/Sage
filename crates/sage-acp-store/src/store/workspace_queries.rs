use rusqlite::{Connection, OptionalExtension, params};
use sage_db::database::Database;

use super::{StoreError, workspace_settle::TurnWorkspaceChanges};

pub type ActiveWorkspaceCapture = (Vec<PendingWorkspaceCaptureRow>, Option<TurnEditScopeInputs>);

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
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnEditScopeInputs, StoreError> {
    edit_scope_inputs_in(
        &database.connection(),
        project_id,
        chat_id,
        session_id,
        turn_id,
    )
}

fn edit_scope_inputs_in(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnEditScopeInputs, StoreError> {
    let has_structured_diff: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM items d WHERE d.project_id=?1 AND d.chat_id=?2 AND d.session_id=?3 AND d.turn_id=?4 AND d.kind = 'fileChangeDiff')",
        params![project_id, chat_id, session_id, turn_id],
        |row| row.get(0),
    )?;
    let mut statement = connection.prepare(
        "SELECT
            CASE
                WHEN (
                    json_extract(i.payload_json, '$.payload.execution.exitCode') IS NOT NULL
                    OR json_extract(i.payload_json, '$.payload.execution.cwd') IS NOT NULL
                ) AND COALESCE(
                    json_extract(i.payload_json, '$.payload.category'),
                    json_extract(i.payload_json, '$.category'),
                    'other'
                ) IN ('read', 'list', 'search')
                THEN 'execute'
                ELSE COALESCE(
                    json_extract(i.payload_json, '$.payload.category'),
                    json_extract(i.payload_json, '$.category'),
                    'other'
                )
            END,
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
    let tool_rows = statement
        .query_map(params![project_id, chat_id, session_id, turn_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TurnEditScopeInputs {
        has_structured_diff,
        tool_rows,
    })
}

pub fn load_turn_workspace_context<T>(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    turn_id: &str,
    root_id: &str,
    select: impl FnOnce(TurnEditScopeInputs) -> Option<T>,
    apply: impl FnOnce(TurnWorkspaceChanges, T) -> TurnWorkspaceChanges,
) -> Result<Option<TurnWorkspaceChanges>, StoreError> {
    let connection = database.connection();
    let Some((key, session)): Option<(String, String)> = connection
        .query_row(
            concat!(
                "SELECT t.client_intent_id,t.session_id FROM turns t
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3 AND t.terminal_at IS NOT NULL AND ",
                crate::store::turn_undo::visible_turn!("t.session_id", "t.id")
            ),
            params![project_id, chat_id, turn_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let inputs = edit_scope_inputs_in(&connection, project_id, chat_id, &session, turn_id)?;
    let Some(plan) = select(inputs) else {
        return Ok(Some(TurnWorkspaceChanges {
            tracked: true,
            truncated: false,
            changes: Vec::new(),
        }));
    };
    let loaded =
        super::workspace_settle::load_workspace_changes_in(&connection, &session, &key, root_id)?;
    Ok(Some(apply(loaded, plan)))
}

pub fn pending_workspace_captures_for_active_turn(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    epoch: u64,
    turn: Option<&str>,
) -> Result<Option<ActiveWorkspaceCapture>, StoreError> {
    let connection = database.connection();
    let active: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND runtime_epoch=?4 AND (?5 IS NULL OR id=?5) AND terminal_at IS NULL)",
        params![project, chat, session, epoch as i64, turn],
        |row| row.get(0),
    )?;
    if !active {
        return Ok(None);
    }
    let rows = pending_workspace_captures(&connection, session)?;
    let scope_inputs = match turn {
        Some(turn_id)
            if connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM items WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND kind IN ('toolCall', 'toolUpdateResult', 'fileChangeDiff'))",
                params![project, chat, session, turn_id],
                |row| row.get::<_, bool>(0),
            )? =>
        {
            Some(edit_scope_inputs_in(&connection, project, chat, session, turn_id)?)
        }
        _ => None,
    };
    Ok(Some((rows, scope_inputs)))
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
    database: &Database,
    session: &str,
    key: &str,
    json: &str,
    untracked: &str,
) -> Result<(), StoreError> {
    let connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("workspace capture storage"))?;
    connection.execute(
        "UPDATE acp_turn_workspace_changes SET terminal_json=CASE WHEN length(CAST(?3 AS BLOB))+length(CAST(root_path AS BLOB))+length(CAST(root_id AS BLOB))+coalesce(length(CAST(baseline_json AS BLOB)),0)<=payload_bytes THEN ?3 WHEN length(CAST(?4 AS BLOB))+length(CAST(root_path AS BLOB))+length(CAST(root_id AS BLOB))+coalesce(length(CAST(baseline_json AS BLOB)),0)<=payload_bytes THEN ?4 ELSE NULL END WHERE session_id=?1 AND client_intent_id=?2 AND result_json IS NULL",
        params![session, key, json, untracked],
    )?;
    Ok(())
}

pub fn discard_terminal_workspace_staging_scopes<'a>(
    database: &Database,
    scopes: impl IntoIterator<Item = (&'a str, &'a str, &'a str, u64, Option<&'a str>)>,
) {
    let Ok(connection) = database.write_connection() else {
        return;
    };
    for (project, chat, session, epoch, turn) in scopes {
        let _ = connection.execute(
            "UPDATE acp_turn_workspace_changes SET terminal_json=NULL WHERE session_id=?3 AND result_json IS NULL AND terminal_json IS NOT NULL AND EXISTS(SELECT 1 FROM turns t WHERE t.session_id=acp_turn_workspace_changes.session_id AND t.client_intent_id=acp_turn_workspace_changes.client_intent_id AND t.project_id=?1 AND t.chat_id=?2 AND t.runtime_epoch=?4 AND (?5 IS NULL OR t.id=?5) AND t.terminal_at IS NULL)",
            params![project, chat, session, epoch as i64, turn],
        );
    }
}
