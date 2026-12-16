//! Durable `chat_lineage` queries and cold-fork external-session rebinding (`P2-1`, `P2-3`).

use rusqlite::{OptionalExtension, params};
use sage_acp_protocol::{
    contract::{SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    intent::ExternalId,
};
use sage_db::database::Database;

use super::{
    StoreError,
    facts::next_projection_revision,
    session_head::{HeadSession, install_head_session},
    sessions::{ensure_one, ensure_session_capacity, update_chat},
};

/// Durable parent lineage recorded when a Chat was forked (`P2-1`, `P2-3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkLineage {
    pub parent_chat_id: SageChatId,
    pub source_session_id: SageAgentSessionId,
    pub source_turn_id: SageTurnId,
}

/// Returns the durable native-fork lineage for `child_chat_id`, if any.
pub fn fork_lineage_for_child(
    database: &Database,
    project_id: &SageProjectId,
    child_chat_id: &SageChatId,
) -> Result<Option<ForkLineage>, StoreError> {
    let conn = database.connection();
    conn.query_row(
        "SELECT parent_chat_id, source_session_id, source_turn_id FROM chat_lineage
         WHERE child_project_id=?1 AND child_chat_id=?2 AND relation='nativeFork' LIMIT 1",
        params![project_id.as_str(), child_chat_id.as_str()],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(parent, sess, turn)| {
        Ok(ForkLineage {
            parent_chat_id: SageChatId::parse(parent)
                .map_err(|_| StoreError::Corrupt("fork parent chat id"))?,
            source_session_id: SageAgentSessionId::parse(sess)
                .map_err(|_| StoreError::Corrupt("fork source session id"))?,
            source_turn_id: SageTurnId::parse(turn)
                .map_err(|_| StoreError::Corrupt("fork source turn id"))?,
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
        let owned: Option<String> = conn
            .query_row(
                "SELECT h.session_id FROM chat_session_heads h
                 JOIN turns t ON t.session_id = h.session_id
                 WHERE h.project_id=?1 AND h.chat_id=?2 AND t.id=?3 LIMIT 1",
                params![project_id.as_str(), &cur, turn_id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(sid) = owned {
            return Ok(Some((
                SageChatId::parse(cur).map_err(|_| StoreError::Corrupt("fork chat id"))?,
                SageAgentSessionId::parse(sid)
                    .map_err(|_| StoreError::Corrupt("fork session id"))?,
            )));
        }
        let next_parent: Option<String> = conn
            .query_row(
                "SELECT parent_chat_id FROM chat_lineage
                 WHERE child_project_id=?1 AND child_chat_id=?2 AND relation='nativeFork' LIMIT 1",
                params![project_id.as_str(), &cur],
                |r| r.get(0),
            )
            .optional()?;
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
    let own_turns: i64 = tx.query_row(
        "SELECT COUNT(*) FROM turns WHERE session_id=?1",
        [session_id.as_str()],
        |r| r.get(0),
    )?;
    if own_turns > 0 {
        return Err(StoreError::Conflict {
            resource: "forkRebind",
        });
    }
    let active_head: Option<String> = tx
        .query_row(
            "SELECT session_id FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2 LIMIT 1",
            params![project_id.as_str(), chat_id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if active_head
        .as_deref()
        .is_some_and(|head| head != session_id.as_str())
    {
        return Err(StoreError::Conflict {
            resource: "forkRebind",
        });
    }
    let (binding_id, binding_digest, harness_version, model_id, capabilities, old_state, existing_ext): (
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
    ) = tx
        .query_row(
            "SELECT binding_id,binding_digest,harness_version,model_id,capabilities_json,state,external_session_id
             FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND residency='cold'",
            params![session_id.as_str(), project_id.as_str(), chat_id.as_str()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(StoreError::Conflict {
            resource: "forkRebind",
        })?;
    if existing_ext.as_deref() == Some(external_session_id.as_str())
        && !matches!(old_state.as_str(), "closed" | "failed" | "incompatible")
    {
        return Ok(session_id.clone());
    }
    ensure_session_capacity(&tx, project_id, chat_id)?;
    let ordinal: i64 = tx.query_row(
        "SELECT COALESCE(MAX(ordinal),-1)+1 FROM agent_sessions WHERE chat_id=?1",
        [chat_id.as_str()],
        |r| r.get(0),
    )?;
    let projection = next_projection_revision(&tx, project_id.as_str(), chat_id.as_str())?;
    tx.execute(
        "DELETE FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2",
        params![project_id.as_str(), chat_id.as_str()],
    )?;
    if !matches!(old_state.as_str(), "closed" | "failed" | "incompatible") {
        if old_state != "closing" {
            ensure_one(
                tx.execute(
                    "UPDATE agent_sessions SET state='closing',residency='cold',revision=revision+1,
                     projection_revision=?2,updated_at=?3 WHERE id=?1",
                    params![session_id.as_str(), projection.get() as i64, now_millis],
                )?,
                "begin closing superseded cold fork head",
            )?;
        }
        ensure_one(
            tx.execute(
                "UPDATE agent_sessions SET state='closed',residency='cold',revision=revision+1,
                 projection_revision=?2,updated_at=?3,terminal_at=?3 WHERE id=?1",
                params![session_id.as_str(), projection.get() as i64, now_millis],
            )?,
            "close superseded cold fork head",
        )?;
    }
    let new_session_id = install_head_session(
        &tx,
        HeadSession {
            project: project_id.as_str(),
            chat: chat_id.as_str(),
            ordinal,
            binding_id: &binding_id,
            binding_digest: &binding_digest,
            harness_version: harness_version.as_deref(),
            model_id: model_id.as_deref(),
            external_session_id: Some(external_session_id.as_str()),
            resumes_session_id: None,
            capabilities_json: &capabilities,
            state: "ready",
        },
        projection,
        now_millis,
    )?;
    crate::session_config::choices::copy(&tx, session_id, &new_session_id)?;
    update_chat(&tx, project_id, chat_id, projection, now_millis)?;
    tx.commit()?;
    Ok(new_session_id)
}
