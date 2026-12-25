use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sage_db::database::Database;

use sage_acp_protocol::contract::{ProjectionRevision, SageAgentSessionId};

use super::{StoreError, facts::ensure_one};

pub(super) struct HeadSession<'a> {
    pub(super) project: &'a str,
    pub(super) chat: &'a str,
    pub(super) ordinal: i64,
    pub(super) binding_id: &'a str,
    pub(super) binding_digest: &'a str,
    pub(super) harness_version: Option<&'a str>,
    pub(super) model_id: Option<&'a str>,
    /// Present only for a session bound to a native thread at install.
    pub(super) external_session_id: Option<&'a str>,
    /// The earlier session of the Chat whose native thread this one resumes.
    pub(super) resumes_session_id: Option<&'a str>,
    pub(super) capabilities_json: &'a str,
    /// `ready` for a session bound to a native thread, else `created`.
    pub(super) state: &'static str,
}

pub(super) fn install_head_session(
    transaction: &Transaction<'_>,
    session: HeadSession<'_>,
    projection: ProjectionRevision,
    now_millis: i64,
) -> Result<SageAgentSessionId, StoreError> {
    let session_id = SageAgentSessionId::new();
    transaction.execute(
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           harness_version,model_id,external_session_id,capabilities_json,state,residency,
           legacy,revision,projection_revision,created_at,updated_at,terminal_at,
           resumes_session_id)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'cold',0,0,?12,?13,?13,NULL,?14)",
        params![
            session_id.as_str(),
            session.project,
            session.chat,
            session.ordinal,
            session.binding_id,
            session.binding_digest,
            session.harness_version,
            session.model_id,
            session.external_session_id,
            session.capabilities_json,
            session.state,
            projection.get() as i64,
            now_millis,
            session.resumes_session_id,
        ],
    )?;
    transaction.execute(
        "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
           item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES(?1,?2,?3,0,0,0,0,0,0,0)",
        params![session.project, session.chat, session_id.as_str()],
    )?;
    increment_session_usage(transaction, session.project)?;
    transaction.execute(
        "DELETE FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
        params![session.project, session.chat],
    )?;
    transaction.execute(
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
         VALUES(?1,?2,?3,?4,?5)",
        params![
            session.project,
            session.chat,
            session_id.as_str(),
            projection.get() as i64,
            now_millis
        ],
    )?;
    Ok(session_id)
}

fn increment_session_usage(transaction: &Transaction<'_>, project: &str) -> Result<(), StoreError> {
    ensure_one(transaction.execute("UPDATE acp_project_usage SET session_count=session_count+1,revision=revision+1 WHERE project_id=?1",[project])?,"project usage")?;
    ensure_one(transaction.execute("UPDATE acp_store_usage SET session_count=session_count+1,revision=revision+1 WHERE singleton=1",[])?,"global usage")
}

/// A Chat's last session once it has no head, with what a started session
/// must share with it to go on from it.
pub struct EndedHead {
    pub session_id: SageAgentSessionId,
    pub binding_id: String,
    pub model_id: Option<String>,
}

/// The session a Chat without a head ran last: the next session started in
/// the Chat goes on from it. `None` while the Chat has a head, or before it
/// ran any session of its own.
pub fn ended_head(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> Result<Option<EndedHead>, StoreError> {
    let row = connection
        .query_row(
            "SELECT s.id,s.binding_id,s.model_id FROM agent_sessions s
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.legacy=0
               AND NOT EXISTS(SELECT 1 FROM chat_session_heads h
                              WHERE h.project_id=?1 AND h.chat_id=?2)
             ORDER BY s.ordinal DESC LIMIT 1",
            params![project, chat],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    row.map(|(id, binding_id, model_id)| {
        Ok(EndedHead {
            session_id: SageAgentSessionId::parse(id)
                .map_err(|_| StoreError::Corrupt("ended session id"))?,
            binding_id,
            model_id,
        })
    })
    .transpose()
}

pub(crate) const RESUMABLE: &str = "external_session_id IS NOT NULL
  AND COALESCE(json_extract(capabilities_json,'$.resumeSession')
            OR json_extract(capabilities_json,'$.loadSession'),0)";

pub(super) fn resumable_conversation(
    connection: &Connection,
    project: &str,
    chat: &str,
    binding: &str,
    before_ordinal: i64,
) -> Result<Option<String>, StoreError> {
    let latest = connection
        .query_row(
            &format!(
                "SELECT p.id, p.state IN ('failed','closed') AND {RESUMABLE}
                    AND NOT EXISTS(SELECT 1 FROM session_facts f WHERE f.session_id=p.id
                      AND f.kind='turnUndoSettled'
                      AND json_extract(f.payload_json,'$.state')='rolledBack')
                 FROM agent_sessions p
                 WHERE p.project_id=?1 AND p.chat_id=?2 AND p.legacy=0 AND p.ordinal<?3
                   AND p.binding_id=?4
                   AND EXISTS(SELECT 1 FROM turns t
                              WHERE t.session_id=p.id AND t.delivery_state='correlated')
                 ORDER BY p.ordinal DESC LIMIT 1"
            ),
            params![project, chat, before_ordinal, binding],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?;
    match latest {
        Some((earlier, true))
            if super::turn_undo::pending_thread_rewind(connection, &earlier)?.is_none() =>
        {
            Ok(Some(earlier))
        }
        _ => Ok(None),
    }
}

pub fn forgets_earlier_messages(
    database: &Database,
    session: &SageAgentSessionId,
) -> Result<bool, StoreError> {
    Ok(database.connection().query_row(
        concat!(
            "WITH RECURSIVE conversation(id,project_id,chat_id,ordinal,resumes) AS (
               SELECT id,project_id,chat_id,ordinal,resumes_session_id
                 FROM agent_sessions WHERE id=?1
               UNION
               SELECT s.id,s.project_id,s.chat_id,s.ordinal,s.resumes_session_id
                 FROM agent_sessions s JOIN conversation c ON s.id=c.resumes)
             SELECT EXISTS(SELECT 1 FROM (SELECT project_id,chat_id,MIN(ordinal) AS ordinal
                                          FROM conversation) start
               JOIN agent_sessions p ON p.project_id=start.project_id
                 AND p.chat_id=start.chat_id AND p.ordinal<start.ordinal AND p.legacy=0
               JOIN turns t ON t.session_id=p.id AND t.delivery_state='correlated'
               WHERE ",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            ")"
        ),
        [session.as_str()],
        |row| row.get(0),
    )?)
}

/// Whether `session` is the one its Chat's next send runs: the Chat's head,
/// or, while the Chat has none, its [`ended_head`].
pub fn runs_next_send(
    connection: &Connection,
    session: &SageAgentSessionId,
) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_session_heads WHERE session_id=?1)
            OR (NOT EXISTS(SELECT 1 FROM chat_session_heads h
                           JOIN agent_sessions s
                             ON s.project_id=h.project_id AND s.chat_id=h.chat_id
                           WHERE s.id=?1)
                AND ?1=(SELECT l.id FROM agent_sessions s
                        JOIN agent_sessions l
                          ON l.project_id=s.project_id AND l.chat_id=s.chat_id
                        WHERE s.id=?1 AND l.legacy=0
                        ORDER BY l.ordinal DESC LIMIT 1))",
        [session.as_str()],
        |row| row.get(0),
    )
}

/// The session `session` goes on from while it has run no turn: the one its
/// Chat ran just before it, when that ran on the same binding. A Chat that
/// changed harness goes on from nothing.
pub fn preceding_session(
    database: &Database,
    session: &SageAgentSessionId,
) -> Result<Option<SageAgentSessionId>, StoreError> {
    let row = database
        .connection()
        .query_row(
            "SELECT p.id,p.binding_id=s.binding_id FROM agent_sessions s
             JOIN agent_sessions p ON p.project_id=s.project_id AND p.chat_id=s.chat_id
             WHERE s.id=?1 AND p.legacy=0 AND p.ordinal<s.ordinal
               AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=s.id)
             ORDER BY p.ordinal DESC LIMIT 1",
            [session.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?;
    row.filter(|(_, same_binding)| *same_binding)
        .map(|(id, _)| {
            SageAgentSessionId::parse(id).map_err(|_| StoreError::Corrupt("preceding session id"))
        })
        .transpose()
}

/// Returns `(chat_id, binding_id)` for a durable session so access seeding can
/// carry a chat's pre-session draft choice into session 1.
pub fn session_chat_and_binding(
    database: &Database,
    session: &SageAgentSessionId,
) -> Result<Option<(String, String)>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT chat_id, binding_id FROM agent_sessions WHERE id=?1",
            [session.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSession {
    pub session_id: String,
    pub binding_id: String,
    pub model_id: Option<String>,
    pub chat_session_ids: Vec<String>,
    pub chat_is_used: bool,
}

pub fn current_or_last_session(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<ChatSession>, StoreError> {
    let connection = database.connection();
    let Some((session_id, binding_id, model_id, chat_is_used)) = connection
        .query_row(
            "SELECT s.id, s.binding_id, s.model_id,
                    EXISTS(SELECT 1 FROM turns t WHERE t.project_id=?1 AND t.chat_id=?2)
                 OR EXISTS(SELECT 1 FROM chat_lineage l
                           WHERE l.child_project_id=?1 AND l.child_chat_id=?2
                             AND l.relation='nativeFork')
             FROM agent_sessions s
             LEFT JOIN chat_session_heads h ON h.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2
             ORDER BY h.session_id IS NOT NULL DESC, s.ordinal DESC LIMIT 1",
            params![project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let chat_session_ids = connection
        .prepare_cached("SELECT id FROM agent_sessions WHERE project_id=?1 AND chat_id=?2")?
        .query_map(params![project_id, chat_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(Some(ChatSession {
        session_id,
        binding_id,
        model_id,
        chat_session_ids,
        chat_is_used,
    }))
}
