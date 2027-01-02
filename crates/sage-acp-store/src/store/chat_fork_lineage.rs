//! Durable `chat_lineage` queries and cold-fork external-session rebinding (`P2-1`, `P2-3`).

use rusqlite::params;
use sage_acp_protocol::{
    contract::{SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::ExternalId,
};
use sage_db::database::Database;

use super::{
    StoreError, chat_change::ChatChange, facts::parse, rows::Rows, store_error::ensure_one,
};

/// Durable parent lineage recorded when a Chat was forked (`P2-1`, `P2-3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkLineage {
    pub parent_chat_id: SageChatId,
    pub source_session_id: SageAgentSessionId,
    pub source_turn_id: SageTurnId,
}

/// Returns true when `chat_id` still exists in durable ACP storage (`P3-2`).
pub fn chat_exists(database: &Database, chat_id: &str) -> Result<bool, StoreError> {
    let exists = database
        .read_connection()
        .one("SELECT EXISTS(SELECT 1 FROM chats WHERE id=?1)", [chat_id])?;
    Ok(exists)
}

/// Returns the durable native-fork lineage for `child_chat_id`, if any.
pub fn fork_lineage_for_child(
    database: &Database,
    project_id: &SageProjectId,
    child_chat_id: &SageChatId,
) -> Result<Option<ForkLineage>, StoreError> {
    let conn = database.connection();
    conn.maybe::<(String, String, String)>(
        "SELECT parent_chat_id, source_session_id, source_turn_id FROM chat_lineage
         WHERE child_project_id=?1 AND child_chat_id=?2 AND relation='nativeFork' LIMIT 1",
        params![project_id.as_str(), child_chat_id.as_str()],
    )?
    .map(|(parent, sess, turn)| {
        Ok(ForkLineage {
            parent_chat_id: parse(parent, SageChatId::parse, "fork parent chat id")?,
            source_session_id: parse(sess, SageAgentSessionId::parse, "fork source session id")?,
            source_turn_id: parse(turn, SageTurnId::parse, "fork source turn id")?,
        })
    })
    .transpose()
}

/// Resolves which Chat and head Session owns `turn_id` within `chat_id` or up to 4
/// native-fork ancestors in one SQLite connection (replaces the 4-hop full-page-load loop, `P2-3`).
pub fn resolve_fork_lineage_chat(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    turn_id: &SageTurnId,
) -> Result<Option<(SageChatId, SageAgentSessionId)>, StoreError> {
    let conn = database.connection();
    let mut cur = chat_id.as_str().to_owned();
    for _ in 0..=4 {
        let owned: Option<String> = conn.maybe(
            "WITH RECURSIVE chain(id,ordinal,binding_id,resumes_session_id,depth) AS (
               SELECT s.id,s.ordinal,s.binding_id,s.resumes_session_id,0
               FROM chat_session_heads h
               JOIN agent_sessions s ON s.id=h.session_id
               WHERE h.project_id=?1 AND h.chat_id=?2
               UNION ALL
               SELECT p.id,p.ordinal,p.binding_id,p.resumes_session_id,c.depth+1
               FROM chain c
               JOIN agent_sessions p ON p.id=c.resumes_session_id
               WHERE c.depth<31 AND p.project_id=?1 AND p.chat_id=?2
                 AND p.binding_id=c.binding_id AND p.ordinal<c.ordinal
             )
             SELECT h.session_id
             FROM chat_session_heads h
             WHERE h.project_id=?1 AND h.chat_id=?2
               AND EXISTS(
                 SELECT 1 FROM turns t
                 JOIN chain c ON c.id=t.session_id
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3
               )
             LIMIT 1",
            params![project_id.as_str(), &cur, turn_id.as_str()],
        )?;
        if let Some(sid) = owned {
            return Ok(Some((
                SageChatId::parse(cur).map_err(|_| StoreError::Corrupt("fork chat id"))?,
                parse(sid, SageAgentSessionId::parse, "fork session id")?,
            )));
        }
        let next_parent: Option<String> = conn.maybe(
            "SELECT parent_chat_id FROM chat_lineage
                 WHERE child_project_id=?1 AND child_chat_id=?2 AND relation='nativeFork' LIMIT 1",
            params![project_id.as_str(), &cur],
        )?;
        match next_parent {
            Some(p) => cur = p,
            None => break,
        }
    }
    Ok(None)
}

/// Replaces an unstarted, cold forked child head session with a fresh immutable head session bound
/// to a newly materialized native fork id after an app restart dropped the harness's in-memory fork
/// before the child's first send (`P2-1`).
pub fn rebind_fork_external_session(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    session_id: &SageAgentSessionId,
    external_session_id: &ExternalId,
    now_millis: i64,
) -> Result<SageAgentSessionId, StoreError> {
    let mut conn = database.connection();
    let tx = conn.transaction()?;
    let own_turns: i64 = tx.one(
        "SELECT COUNT(*) FROM turns WHERE session_id=?1",
        [session_id.as_str()],
    )?;
    if own_turns > 0 {
        return Err(StoreError::Conflict("forkRebind"));
    }
    let active_head: Option<String> = tx.maybe(
        "SELECT session_id FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2 LIMIT 1",
        params![project_id.as_str(), chat_id.as_str()],
    )?;
    if active_head
        .as_deref()
        .is_some_and(|head| head != session_id.as_str())
    {
        return Err(StoreError::Conflict("forkRebind"));
    }
    let (old_state, existing_ext): (String, Option<String>) = tx
        .maybe(
            "SELECT state,external_session_id
             FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND residency='cold'",
            params![session_id.as_str(), project_id.as_str(), chat_id.as_str()],
        )?
        .ok_or(StoreError::Conflict("forkRebind"))?;
    if existing_ext.as_deref() == Some(external_session_id.as_str())
        && !matches!(old_state.as_str(), "closed" | "failed" | "incompatible")
    {
        return Ok(session_id.clone());
    }
    let has_lineage: bool = tx.one(
        "SELECT EXISTS(SELECT 1 FROM chat_lineage WHERE child_chat_id=?1)",
        [chat_id.as_str()],
    )?;
    if old_state != "ready" || !has_lineage {
        return Err(StoreError::Conflict("forkRebind"));
    }
    let change = ChatChange::begin(&tx, project_id, chat_id, now_millis)?;
    ensure_one(
        tx.execute(
            "UPDATE agent_sessions SET external_session_id=?2,revision=revision+1,
             projection_revision=?3,updated_at=?4 WHERE id=?1",
            params![
                session_id.as_str(),
                external_session_id.as_str(),
                change.projection.get() as i64,
                now_millis
            ],
        )?,
        "rebind unstarted cold fork head in place",
    )?;
    change.publish()?;
    tx.commit()?;
    Ok(session_id.clone())
}
