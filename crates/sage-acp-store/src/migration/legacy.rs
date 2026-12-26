use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::{error::SqliteResultExt, query::Query};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{
    identity::{hex_digest, legacy_binding_digest, legacy_turn_id},
    limits::{BYTES_PER_TURN, ITEMS_PER_TURN},
};

const LEGACY_CAPABILITIES: &str = "{\"schemaVersion\":1,\"protocolVersion\":\"legacy\",\"newSession\":false,\"resumeSession\":false,\"loadSession\":false,\"closeSession\":false,\"prompt\":false,\"cancel\":false,\"nativeSessionFork\":false,\"activeTurnSteer\":false,\"childConversationProjection\":false,\"childTranscriptRead\":false,\"collaborationEventProjection\":false,\"multiRootExtensionSchemaId\":null,\"modelCount\":0,\"configCount\":0}";

struct LegacySession {
    id: String,
    project_id: String,
    chat_id: String,
    binding_id: String,
    harness_version: Option<String>,
}

struct LegacyEvent {
    id: String,
    sequence: i64,
    payload: String,
    created_at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(dead_code, reason = "a message is only checked, never read")]
struct LegacyMessage {
    role: LegacyRole,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum LegacyRole {
    User,
    Assistant,
    System,
}

/// Version 5. The rows were admitted before the backup of this database was made.
pub(super) fn convert(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.script(
        "ALTER TABLE session_events RENAME TO legacy_session_events_v4;
         ALTER TABLE agent_sessions RENAME TO legacy_agent_sessions_v4;",
    )?;
    transaction.script(include_str!(
        "../../migrations/005_acp_session_foundation.sql"
    ))?;
    transaction.script(
        "INSERT INTO chats
         (id, project_id, ordinal, title, projection_revision, created_at, updated_at)
         SELECT id, project_id,
                row_number() OVER (PARTITION BY project_id ORDER BY position, created_at, id) - 1,
                title, 0, created_at, updated_at
         FROM workbench_tabs WHERE kind='chat'
         ORDER BY project_id, position, created_at, id;
         INSERT INTO chat_tabs(project_id, chat_id, tab_id, attached_at)
         SELECT project_id, id, id, updated_at FROM workbench_tabs WHERE kind='chat'
         ORDER BY project_id, position, created_at, id;",
    )?;
    for session in transaction.rows(
        "SELECT id, project_id, chat_tab_id, harness_id, harness_version
         FROM legacy_agent_sessions_v4 ORDER BY chat_tab_id, created_at, id",
        [],
        |row| {
            Ok(LegacySession {
                id: row.get(0)?,
                project_id: row.get(1)?,
                chat_id: row.get(2)?,
                binding_id: row.get(3)?,
                harness_version: row.get(4)?,
            })
        },
    )? {
        convert_session(transaction, &session)?;
        convert_events(transaction, &session)?;
    }
    transaction.script(include_str!("ledger.sql"))?;
    transaction.script(
        "DROP TABLE legacy_session_events_v4;
         DROP TABLE legacy_agent_sessions_v4;",
    )
}

fn convert_session(transaction: &Transaction<'_>, session: &LegacySession) -> AppResult<()> {
    transaction.run(
        "INSERT INTO agent_sessions (
           id, project_id, chat_id, ordinal, binding_id, binding_digest,
           harness_version, model_id, external_session_id, capabilities_json,
           state, residency, legacy, revision, projection_revision,
           created_at, updated_at, terminal_at
         )
         SELECT id, project_id, chat_tab_id,
                (SELECT COUNT(*) FROM legacy_agent_sessions_v4 e
                 WHERE e.chat_tab_id=s.chat_tab_id
                   AND (e.created_at, e.id) < (s.created_at, s.id)),
                harness_id, ?2, harness_version, model_id, external_session_id, ?3,
                'closed', 'cold', 1, 0, 0, created_at, updated_at, updated_at
         FROM legacy_agent_sessions_v4 s WHERE id=?1",
        params![
            session.id,
            legacy_binding_digest(&session.binding_id, &session.harness_version),
            LEGACY_CAPABILITIES
        ],
    )?;
    transaction.run(
        "INSERT INTO session_runtime_epochs (
           project_id, chat_id, session_id, runtime_epoch, state,
           artifact_digest, started_at, terminal_at, exit_kind
         )
         SELECT project_id, chat_tab_id, id, 0, 'legacy', NULL,
                created_at, updated_at, 'legacyMigration'
         FROM legacy_agent_sessions_v4 WHERE id=?1",
        [&session.id],
    )?;
    Ok(())
}

fn convert_events(transaction: &Transaction<'_>, session: &LegacySession) -> AppResult<()> {
    let mut statement = transaction
        .prepare(
            "SELECT id, sequence, payload_json, created_at FROM legacy_session_events_v4
             WHERE session_id=?1 ORDER BY sequence",
        )
        .db()?;
    let mut rows = statement.query([&session.id]).db()?;
    let mut ordinal = 0;
    let mut turn = Vec::with_capacity(ITEMS_PER_TURN);
    let mut turn_bytes = 0;
    while let Some(row) = rows.next().db()? {
        let event = LegacyEvent {
            id: row.get(0).db()?,
            sequence: row.get(1).db()?,
            payload: row.get(2).db()?,
            created_at: row.get(3).db()?,
        };
        serde_json::from_str::<LegacyMessage>(&event.payload)
            .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
        if turn.len() == ITEMS_PER_TURN || turn_bytes + event.payload.len() > BYTES_PER_TURN {
            write_turn(transaction, session, ordinal, &turn)?;
            ordinal += 1;
            turn.clear();
            turn_bytes = 0;
        }
        turn_bytes += event.payload.len();
        turn.push(event);
    }
    write_turn(transaction, session, ordinal, &turn)
}

fn write_turn(
    transaction: &Transaction<'_>,
    session: &LegacySession,
    ordinal: i64,
    events: &[LegacyEvent],
) -> AppResult<()> {
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Ok(());
    };
    let turn_id = legacy_turn_id(&session.id, first.sequence, last.sequence);
    transaction.run(
        "INSERT INTO turns (
           id, project_id, chat_id, session_id, runtime_epoch, ordinal,
           client_intent_id, state, delivery_state, revision,
           created_at, updated_at, terminal_at
         ) VALUES (?1,?2,?3,?4,0,?5,?6,'completed','correlated',0,?7,?8,?8)",
        params![
            turn_id,
            session.project_id,
            session.chat_id,
            session.id,
            ordinal,
            format!("legacy-{ordinal}"),
            first.created_at,
            last.created_at
        ],
    )?;
    let mut aggregate = Sha256::new();
    for event in events {
        let digest = hex_digest(event.payload.as_bytes());
        aggregate.update(digest.as_bytes());
        transaction.run(
            "INSERT INTO items (
               id, project_id, chat_id, session_id, turn_id, runtime_epoch,
               ordinal, origin, activity_id, kind, lifecycle, tool_state,
               external_item_id, payload_json, payload_bytes, payload_digest,
               revision, created_at, updated_at, terminal_at
             ) VALUES (
               ?1,?2,?3,?4,?5,0,?6,'primary',NULL,'text','completed',NULL,
               NULL,?7,?8,?9,0,?10,?10,?10
             )",
            params![
                event.id,
                session.project_id,
                session.chat_id,
                session.id,
                turn_id,
                event.sequence,
                event.payload,
                event.payload.len() as i64,
                digest,
                event.created_at
            ],
        )?;
    }
    let fact = json!({
        "firstSequence": first.sequence,
        "lastSequence": last.sequence,
        "itemCount": events.len(),
        "aggregateDigest": format!("{:x}", aggregate.finalize())
    })
    .to_string();
    transaction.run(
        "INSERT INTO session_facts (
           project_id, chat_id, session_id, sequence, turn_id, kind,
           payload_json, payload_bytes, payload_digest,
           projection_revision, created_at
         ) VALUES (?1,?2,?3,?4,?5,'legacyTurnRange',?6,?7,?8,?4,?9)",
        params![
            session.project_id,
            session.chat_id,
            session.id,
            ordinal + 1,
            turn_id,
            fact,
            fact.len() as i64,
            hex_digest(fact.as_bytes()),
            last.created_at
        ],
    )?;
    Ok(())
}
