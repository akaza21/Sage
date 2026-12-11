//! Native evidence keeps its terminal instant across command cleanup and replay.
use super::super::{StoreError, facts};
use rusqlite::{OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::database::Database;

const REFUSAL_SQL: &str = "SELECT created_at FROM session_facts WHERE project_id=?1 AND chat_id=?2
         AND kind='commandSignInRefusal' AND json_extract(payload_json,'$.clientIntentId')=?3 LIMIT 1";
const TERMINAL_SQL: &str = "SELECT terminal_at FROM turns
         WHERE project_id=?1 AND chat_id=?2 AND client_intent_id=?3 AND session_id=?4 AND terminal_at IS NOT NULL
         UNION ALL
         SELECT terminal_at FROM agent_sessions
         WHERE project_id=?1 AND chat_id=?2 AND id=?4 AND terminal_at IS NOT NULL
           AND EXISTS(SELECT 1 FROM session_facts WHERE project_id=?1 AND chat_id=?2 AND session_id=?4
             AND kind IN ('sessionStartIntent','sessionActivateIntent')
             AND json_extract(payload_json,'$.clientIntentId')=?3)
         LIMIT 1";
const SESSION_SQL: &str = "SELECT session_id FROM session_facts WHERE project_id=?1 AND chat_id=?2
             AND kind IN ('sessionStartIntent','sessionActivateIntent')
             AND json_extract(payload_json,'$.clientIntentId')=?3 LIMIT 1";

pub struct RefusalCommand<'a> {
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub client_intent_id: &'a str,
    pub session_id: Option<&'a str>,
}

pub fn command_terminal_at(
    database: &Database,
    command: RefusalCommand<'_>,
    now_millis: i64,
) -> AppResult<Result<i64, StoreError>> {
    let mut connection = database.write_connection()?;
    Ok(command_terminal_at_in(&mut connection, command, now_millis))
}

pub(crate) fn command_terminal_at_in(
    connection: &mut rusqlite::Connection,
    command: RefusalCommand<'_>,
    now_millis: i64,
) -> Result<i64, StoreError> {
    let transaction = connection.transaction()?;
    let original = transaction
        .query_row(
            REFUSAL_SQL,
            params![
                command.project_id,
                command.chat_id,
                command.client_intent_id
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    if let Some(original) = original {
        return Ok(original);
    }
    // Start requests have no session ID yet. Resolve the sparse command intent
    // once, then use primary/unique keys for the terminal resource itself.
    let session_id = match command.session_id {
        Some(id) => id.to_owned(),
        None => transaction.query_row(
            SESSION_SQL,
            params![
                command.project_id,
                command.chat_id,
                command.client_intent_id
            ],
            |row| row.get::<_, String>(0),
        )?,
    };
    let terminal_at = transaction
        .query_row(
            TERMINAL_SQL,
            params![
                command.project_id,
                command.chat_id,
                command.client_intent_id,
                session_id,
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(now_millis);

    // Configuration commands need no terminal Turn or Session. Persist their
    // own terminal fact through the same capacity-accounted native ledger.
    let revision = transaction.query_row(
        "SELECT projection_revision FROM agent_sessions WHERE project_id=?1 AND chat_id=?2 AND id=?3",
        params![command.project_id, command.chat_id, session_id], |row| row.get::<_, i64>(0),
    )?;
    let payload = serde_json::json!({ "clientIntentId": command.client_intent_id }).to_string();
    facts::append_fact_payload(
        &transaction,
        command.project_id,
        command.chat_id,
        &session_id,
        None,
        "commandSignInRefusal",
        &payload,
        facts::projection_from_i64(revision)?,
        terminal_at,
    )?;
    transaction.commit()?;
    Ok(terminal_at)
}
