use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::{
    contract::{SafeText, SageChatId, SageProjectId},
    intent::ExternalId,
    lifecycle::TurnState,
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;
use serde::Serialize;

use super::{StoreError, parse_turn_state, session_surface};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStatus {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub title: SafeText<8192>,
    pub latest_turn: Option<TurnStatus>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStatus {
    pub state: TurnState,
    pub updated_at: i64,
    pub created_at: i64,
    pub terminal_at: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sign_in: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted_on_close: bool,
}

pub fn session_binding_id(
    database: &Database,
    session_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT binding_id FROM agent_sessions WHERE id=?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn session_binding_ids<'a>(
    database: &Database,
    session_ids: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, String> {
    let connection = database.connection();
    let mut out = HashMap::new();
    for id in session_ids {
        if let Ok(Some(b)) = connection
            .query_row(
                "SELECT binding_id FROM agent_sessions WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
        {
            out.insert(id.to_owned(), b);
        }
    }
    out
}

pub fn session_is_live(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<bool, StoreError> {
    let conn = database.read_connection();
    let mut stmt = conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM agent_sessions
         WHERE project_id=?1 AND chat_id=?2 AND id=?3
           AND state IN ('created','starting','recovering','ready','active'))",
    )?;
    Ok(stmt.query_row(params![project_id, chat_id, session_id], |row| row.get(0))?)
}

pub fn latest_active_turn_for_chat(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<(String, String, u64, String)>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT s.binding_id, t.session_id, t.runtime_epoch, t.id
             FROM turns t
             JOIN agent_sessions s ON s.id = t.session_id
             WHERE t.project_id=?1 AND t.chat_id=?2
               AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
             ORDER BY t.created_at DESC LIMIT 1",
            params![project_id, chat_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get::<_, i64>(2)?.max(0) as u64,
                    row.get(3)?,
                ))
            },
        )
        .optional()?)
}

pub fn session_capabilities_json(
    database: &Database,
    session_id: &str,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            [session_id, project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn undoable_turn_capabilities(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<Option<String>, StoreError> {
    let connection = database.connection();
    crate::store::turn_undo::intent::ensure_settled_in(&connection, project, chat)?;
    if !crate::is_undoable_turn(&connection, project, chat, session, turn)? {
        return Ok(None);
    }
    connection
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            [session, project, chat],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict { resource: "session" })
        .map(Some)
}

pub fn delegated_subthread_lineage(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
) -> Result<Option<(String, String)>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT parent_chat_id, root_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, child_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn child_thread_parent_id(
    database: &Database,
    item_id: &str,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    runtime_epoch: i64,
    agent_key: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT o.parent_thread_id FROM acp_child_thread_bindings b
         JOIN acp_child_thread_owners o ON o.native_child_thread_id=b.native_child_thread_id
         WHERE b.item_id=?1 AND b.project_id=?2 AND b.chat_id=?3
           AND b.session_id=?4 AND b.runtime_epoch=?5
           AND b.native_child_thread_id=?6
           AND o.project_id=b.project_id AND o.chat_id=b.chat_id
           AND o.session_id=b.session_id AND o.runtime_epoch=b.runtime_epoch
           AND length(o.source) > 0",
            params![
                item_id,
                project_id,
                chat_id,
                session_id,
                runtime_epoch,
                agent_key
            ],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn turn_client_intent_id(
    database: &Database,
    session_id: &str,
    turn_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT client_intent_id FROM turns WHERE session_id=?1 AND id=?2",
            params![session_id, turn_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn background_output_session_and_activity(
    database: &Database,
    owner: &RuntimeOwner,
    task: &str,
) -> Result<Option<(String, String, Option<ExternalId>)>, StoreError> {
    let connection = database.connection();
    let (s, p, c) = (
        owner.session_id.as_str(),
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
    );
    let Some((external, capabilities)) = connection
        .query_row(
            "SELECT external_session_id, capabilities_json FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![s, p, c],
            |row| row.get::<_, Option<String>>(0).map(|id| id.zip(row.get(1).ok())),
        )
        .optional()?
        .flatten()
    else {
        return Ok(None);
    };
    let activity = session_surface::read(&connection, p, c, s)
        .ok()
        .flatten()
        .and_then(|(surface, _)| surface.activity_id(task).cloned());
    Ok(Some((external, capabilities, activity)))
}

pub fn background_output_tool_payload(
    database: &Database,
    owner: &RuntimeOwner,
    external_item_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT payload_json FROM items
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND runtime_epoch=?4
               AND external_item_id=?5 AND kind='toolCall'
             ORDER BY rowid DESC LIMIT 1",
            params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64,
                external_item_id
            ],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn tool_output_spill_digest(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    item_id: &str,
) -> Result<Option<String>, StoreError> {
    let encoded: Option<String> = database
        .read_connection()
        .query_row(
            "SELECT payload_json FROM items
             WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND session_id=?4 AND kind='toolCall'
             LIMIT 1",
            params![item_id, project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(json) = encoded else { return Ok(None) };
    match serde_json::from_str::<sage_acp_protocol::intent::NormalizedPayload>(&json) {
        Ok(sage_acp_protocol::intent::NormalizedPayload::ToolCall { execution, .. }) => {
            Ok(execution
                .output_spill
                .map(|spill| spill.digest.as_str().to_owned()))
        }
        _ => Ok(None),
    }
}

pub fn load_chat_statuses(
    database: &Database,
    project_id: SageProjectId,
    chat_ids: Vec<SageChatId>,
) -> Result<Vec<ChatStatus>, StoreError> {
    let connection = database.read_connection();
    let mut seen = HashSet::with_capacity(chat_ids.len());
    let mut statuses = Vec::with_capacity(chat_ids.len());
    for chat_id in chat_ids {
        if !seen.insert(chat_id.as_str().to_owned()) {
            continue;
        }
        let welcome = crate::legacy_welcome_turn_id(&connection, chat_id.as_str())?;
        match load_chat_status(&connection, project_id.clone(), chat_id, welcome.as_deref()) {
            Ok(status) => statuses.push(status),
            Err(StoreError::Conflict { resource: "chat" }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(statuses)
}

pub fn load_chat_status(
    connection: &Connection,
    project_id: SageProjectId,
    chat_id: SageChatId,
    excluded_turn: Option<&str>,
) -> Result<ChatStatus, StoreError> {
    let row = connection
        .query_row(
            concat!(
                "SELECT c.title,t.state,t.updated_at,t.created_at,t.terminal_at,t.id,t.session_id FROM chats c LEFT JOIN turns t ON t.id=(
                 SELECT latest.id FROM turns latest
                 WHERE latest.session_id=(SELECT s.id FROM agent_sessions s
                   WHERE s.project_id=c.project_id AND s.chat_id=c.id
                     AND EXISTS(SELECT 1 FROM turns present WHERE present.session_id=s.id AND present.id<>?3 AND ",
                crate::store::turn_undo::visible_turn!("present.session_id", "present.id"),
                ")
                   ORDER BY s.ordinal DESC,s.id DESC LIMIT 1)
                 AND latest.id<>?3 AND ",
                crate::store::turn_undo::visible_turn!("latest.session_id", "latest.id"),
                " ORDER BY latest.ordinal DESC,latest.id DESC LIMIT 1)
                 WHERE c.project_id=?1 AND c.id=?2"
            ),
            params![
                project_id.as_str(),
                chat_id.as_str(),
                excluded_turn.unwrap_or("")
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::Conflict { resource: "chat" })?;
    let latest_turn = row
        .1
        .map(|state| {
            let state = parse_turn_state(&state)?;
            let turn = row.5.as_deref().unwrap_or_default();
            let session = row.6.as_deref().unwrap_or_default();
            Ok::<_, StoreError>(TurnStatus {
                sign_in: state == TurnState::Failed && signed_out(connection, turn, session)?,
                interrupted_on_close: state == TurnState::Failed
                    && interrupted_on_close(connection, turn, session)?,
                background: row.4.is_some()
                    && session_surface::runs_background_work_in(
                        connection,
                        project_id.as_str(),
                        chat_id.as_str(),
                        session,
                    )
                    .unwrap_or(false),
                state,
                updated_at: row.2.ok_or(StoreError::Corrupt("turn timestamp"))?,
                created_at: row.3.ok_or(StoreError::Corrupt("turn timestamp"))?,
                terminal_at: row.4,
            })
        })
        .transpose()?;
    Ok(ChatStatus {
        project_id,
        chat_id,
        title: SafeText::new("chatTitle", row.0).map_err(|_| StoreError::Corrupt("chat title"))?,
        latest_turn,
    })
}

fn signed_out(connection: &Connection, turn: &str, session: &str) -> Result<bool, StoreError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM acp_turn_terminal_reasons
             WHERE session_id=?1 AND turn_id=?2 AND kind='authRequired' LIMIT 1",
            params![session, turn],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn interrupted_on_close(
    connection: &Connection,
    turn: &str,
    session: &str,
) -> Result<bool, StoreError> {
    let row: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT kind, message FROM acp_turn_terminal_reasons
             WHERE session_id=?1 AND turn_id=?2 LIMIT 1",
            params![session, turn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.is_some_and(|(kind, msg)| {
        kind == "other"
            && msg.as_deref().is_some_and(|m| {
                let lower = m.to_ascii_lowercase();
                lower.contains("sage closed before this turn finished")
                    || lower.contains("stopped by sage before this turn finished")
                    || lower.contains("terminated by sage")
            })
    }))
}
