//! Durable native turn correlations and admission of conversation targets.
use rusqlite::{Connection, Transaction, params};
use sage_acp_protocol::{
    contract::SageTurnId, intent::ExternalId, session_control::ConversationTarget,
};
use sage_db::database::Database;

use super::{AdapterStoreOwner, StoreError, facts::SessionWrite, rows::Rows};

pub(crate) mod prompt;

use sage_acp_core::OLDER_MESSAGES;

/// Walks up to 32 intra-chat continuation sessions starting from the chat's
/// current head (`?1=project_id`, `?2=chat_id`, `?3=head_session_id`).
macro_rules! chain_cte {
    () => {
        "WITH RECURSIVE chain(id,ordinal,binding_id,resumes_session_id,depth) AS (
           SELECT s.id,s.ordinal,s.binding_id,s.resumes_session_id,0
           FROM chat_session_heads h
           JOIN agent_sessions s ON s.id=h.session_id
           WHERE h.project_id=?1 AND h.chat_id=?2 AND h.session_id=?3
           UNION ALL
           SELECT p.id,p.ordinal,p.binding_id,p.resumes_session_id,c.depth+1
           FROM chain c
           JOIN agent_sessions p ON p.id=c.resumes_session_id
           WHERE c.depth<31 AND p.project_id=?1 AND p.chat_id=?2
             AND p.binding_id=c.binding_id AND p.ordinal<c.ordinal
         ) "
    };
}
pub(super) use chain_cte;

pub fn record_native_turn(
    tx: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    native: &ExternalId,
    now: i64,
) -> Result<(), StoreError> {
    let existing: Option<String> = tx.maybe(
        "SELECT json_extract(payload_json,'$.nativeTurnId') FROM session_facts
         WHERE session_id=?1 AND turn_id=?2 AND kind='nativeTurnTarget' LIMIT 1",
        params![owner.owner.session_id.as_str(), owner.turn_id.as_str()],
    )?;
    if let Some(existing) = existing {
        return if existing == native.as_str() {
            Ok(())
        } else {
            Err(StoreError::Corrupt("native turn target"))
        };
    }
    SessionWrite::begin(tx, owner, now)?.fact(
        "nativeTurnTarget",
        &serde_json::json!({"nativeTurnId":native}).to_string(),
    )
}

pub(crate) fn native_turn_id_in(
    connection: &Connection,
    project: &str,
    chat: &str,
    turn: &str,
) -> Result<Option<String>, StoreError> {
    Ok(connection.maybe(
        "SELECT json_extract(f.payload_json,'$.nativeTurnId')
         FROM turns t
         JOIN session_facts f
           ON f.session_id=t.session_id AND f.turn_id=t.id AND f.kind='nativeTurnTarget'
         WHERE t.id=?3 AND t.project_id=?1 AND t.chat_id=?2
         LIMIT 1",
        params![project, chat, turn],
    )?)
}

/// Both operations require a finished, visible prompted turn of the idle head
/// (or an ancestor linked via `resumes_session_id` in the same continuation
/// chain). A compacted prefix is never admitted even if the caller retained an
/// old page.
pub fn target(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<ConversationTarget, StoreError> {
    let found: Option<(String, i64, i64)> = connection.maybe(
        concat!(
            chain_cte!(),
            "SELECT t.session_id,c.ordinal,t.ordinal
             FROM turns t JOIN chain c ON c.id=t.session_id
             WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?4
               AND t.terminal_at IS NOT NULL AND t.delivery_state='correlated' AND ",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            " AND ",
            super::prompted_turn!("t.session_id", "t.id"),
            " AND NOT EXISTS(
                SELECT 1 FROM turns busy JOIN chain bc ON bc.id=busy.session_id
                WHERE busy.terminal_at IS NULL)
              AND NOT EXISTS(
                SELECT 1 FROM items compact
                JOIN turns ct ON ct.id=compact.turn_id
                JOIN chain cc ON cc.id=ct.session_id
                WHERE (cc.ordinal>c.ordinal OR (cc.ordinal=c.ordinal AND ct.ordinal>=t.ordinal))
                  AND compact.kind='compactionNotice')
              AND NOT EXISTS(
                SELECT 1 FROM session_facts f
                JOIN turns ct ON ct.id=f.turn_id
                JOIN chain cc ON cc.id=ct.session_id
                WHERE f.session_id=ct.session_id
                  AND (cc.ordinal>c.ordinal OR (cc.ordinal=c.ordinal AND ct.ordinal>=t.ordinal))
                  AND f.kind='sessionActivity'
                  AND json_extract(f.payload_json,'$.k')='compaction'
                  AND json_extract(f.payload_json,'$.s')='completed')"
        ),
        params![project, chat, session, turn],
    )?;
    let (turn_session, session_ordinal, turn_ordinal) =
        found.ok_or(StoreError::Conflict("rewindTarget"))?;
    let native: Option<String> = connection.maybe(
        "SELECT json_extract(payload_json,'$.nativeTurnId') FROM session_facts
         WHERE session_id=?1 AND turn_id=?2 AND kind='nativeTurnTarget' LIMIT 1",
        params![&turn_session, turn],
    )?;
    let prompt_digest = if native.is_none() {
        digest_identity_in(connection, session, &turn_session, turn)?
    } else {
        None
    };
    if native.is_none() && prompt_digest.is_none() {
        return Err(StoreError::RewindUnavailable {
            reason: OLDER_MESSAGES,
        });
    }
    let previous_inclusive_native_turn_id = previous_inclusive_native_turn_in(
        connection,
        project,
        chat,
        session,
        session_ordinal,
        turn_ordinal,
    )?;
    // Native receipts stand alone, including in legacy history. Only a
    // send-time digest needs a position among proven delivered prompts.
    let following: i64 = if native.is_some() {
        0
    } else {
        connection.one(
            concat!(
                chain_cte!(),
                "SELECT COUNT(*) FROM items i
                 JOIN turns t ON t.id=i.turn_id
                 JOIN chain cc ON cc.id=t.session_id
                 WHERE t.delivery_state='correlated'
                   AND (cc.ordinal>?4 OR (cc.ordinal=?4 AND t.ordinal>=?5))
                   AND i.kind='text'
                   AND (json_extract(i.payload_json,'$.kind')='userPrompt'
                     OR (json_extract(i.payload_json,'$.payload.role')='user'
                       AND (cc.ordinal>?4 OR t.ordinal>?5)))
                   AND ",
                super::turn_undo::visible_turn!("t.session_id", "t.id")
            ),
            params![project, chat, session, session_ordinal, turn_ordinal],
        )?
    };
    Ok(ConversationTarget {
        turn_id: SageTurnId::parse(turn).map_err(|_| StoreError::Corrupt("rewind turn"))?,
        native_turn_id: native
            .map(|id| {
                ExternalId::new("nativeTurnId", id).map_err(|_| StoreError::Corrupt("native turn"))
            })
            .transpose()?,
        inclusive_native_turn_id: None,
        previous_inclusive_native_turn_id,
        following_messages: u32::try_from(following)
            .map_err(|_| StoreError::Corrupt("rewind position"))?,
        prompt_digest,
    })
}

fn previous_inclusive_native_turn_in(
    connection: &Connection,
    project: &str,
    chat: &str,
    head_session: &str,
    session_ordinal: i64,
    turn_ordinal: i64,
) -> Result<Option<ExternalId>, StoreError> {
    let prev: Option<(String, String)> = connection.maybe(
        concat!(
            chain_cte!(),
            "SELECT t.session_id,t.id
             FROM turns t JOIN chain c ON c.id=t.session_id
             WHERE (c.ordinal<?4 OR (c.ordinal=?4 AND t.ordinal<?5))
               AND t.terminal_at IS NOT NULL
               AND t.delivery_state='correlated'
               AND ",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            " ORDER BY c.ordinal DESC,t.ordinal DESC LIMIT 1"
        ),
        params![project, chat, head_session, session_ordinal, turn_ordinal],
    )?;
    let Some((prev_session, prev_turn)) = prev else {
        return Ok(None);
    };
    let native: Option<String> = connection.maybe(
        "SELECT json_extract(payload_json,'$.nativeTurnId') FROM session_facts
         WHERE session_id=?1 AND turn_id=?2 AND kind='nativeTurnTarget' LIMIT 1",
        params![prev_session, prev_turn],
    )?;
    if native.is_none() && requires_previous_native_target(connection, head_session)? {
        return Err(StoreError::RewindUnavailable {
            reason: OLDER_MESSAGES,
        });
    }
    native
        .map(|id| {
            ExternalId::new("nativeTurnId", id)
                .map_err(|_| StoreError::Corrupt("previous inclusive native turn"))
        })
        .transpose()
}

fn requires_previous_native_target(
    connection: &Connection,
    head_session: &str,
) -> Result<bool, StoreError> {
    Ok(connection
        .maybe(
            "SELECT COALESCE(json_extract(capabilities_json,'$.rewind.targets')='anyTurn'
                      AND json_extract(capabilities_json,'$.rewind.forkRebind')=1,0)
             FROM agent_sessions WHERE id=?1",
            [head_session],
        )?
        .unwrap_or(false))
}

/// Page decoration uses the same durable identity rule as target admission:
/// a native turn id, or a send-time prompt digest where the session's offer
/// admits one (see `digest_identity_in`). Delivery must be proven even when a
/// queued prompt already has a digest.
pub fn has_identity(
    connection: &Connection,
    session: &str,
    turn: &str,
) -> Result<bool, StoreError> {
    let identity: Option<(bool, bool)> = connection.maybe(
        "SELECT t.delivery_state='correlated', EXISTS(SELECT 1 FROM session_facts f
           WHERE f.session_id=t.session_id AND f.turn_id=t.id AND f.kind='nativeTurnTarget'
             AND json_extract(f.payload_json,'$.nativeTurnId') IS NOT NULL)
         FROM turns t WHERE t.session_id=?1 AND t.id=?2",
        params![session, turn],
    )?;
    let Some((delivered, native)) = identity else {
        return Ok(false);
    };
    Ok(delivered && (native || digest_identity_in(connection, session, session, turn)?.is_some()))
}

/// The send-time prompt digest that identifies `turn`, if the head session's
/// offer admits one. An `anyTurn` offer addresses turns by native id only, so
/// under it a digest is never an identity: such a turn is neither offered nor
/// admitted, and the binding's refusal stays a backstop.
fn digest_identity_in(
    connection: &Connection,
    head_session: &str,
    turn_session: &str,
    turn: &str,
) -> Result<Option<[u8; 32]>, StoreError> {
    let native_only: bool = connection
        .maybe(
            "SELECT COALESCE(json_extract(capabilities_json,'$.rewind.targets')='anyTurn',0)
             FROM agent_sessions WHERE id=?1",
            [head_session],
        )?
        .unwrap_or(false);
    if native_only {
        return Ok(None);
    }
    prompt::digest(connection, turn_session, turn)
}

pub fn suffix(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<Vec<SageTurnId>, StoreError> {
    suffix_in(&database.connection(), project, chat, session, turn)
}

pub(crate) fn suffix_in(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<Vec<SageTurnId>, StoreError> {
    Ok(
        suffix_with_sessions_in(connection, project, chat, session, turn)?
            .into_iter()
            .map(|(_, id)| id)
            .collect(),
    )
}

pub(crate) fn suffix_with_sessions_in(
    connection: &Connection,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<Vec<(String, SageTurnId)>, StoreError> {
    // Validate the boundary before reserving any effect.
    target(connection, project, chat, session, turn)?;
    let (target_s_ord, target_t_ord): (i64, i64) = connection
        .maybe(
            concat!(
                chain_cte!(),
                "SELECT c.ordinal,t.ordinal
                 FROM turns t JOIN chain c ON c.id=t.session_id
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?4 LIMIT 1"
            ),
            params![project, chat, session, turn],
        )?
        .ok_or(StoreError::Conflict("rewindTarget"))?;
    let rows: Vec<(String, String)> = connection.rows(
        concat!(
            chain_cte!(),
            "SELECT t.session_id,t.id
             FROM turns t JOIN chain c ON c.id=t.session_id
             WHERE (c.ordinal>?4 OR (c.ordinal=?4 AND t.ordinal>=?5)) AND ",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            " ORDER BY c.ordinal DESC,t.ordinal DESC LIMIT 101"
        ),
        params![project, chat, session, target_s_ord, target_t_ord],
    )?;
    if rows.len() > 100 {
        return Err(StoreError::PayloadTooLarge);
    }
    rows.into_iter()
        .map(|(session_id, id)| {
            let turn_id =
                SageTurnId::parse(id).map_err(|_| StoreError::Corrupt("rewind suffix"))?;
            Ok((session_id, turn_id))
        })
        .collect()
}
