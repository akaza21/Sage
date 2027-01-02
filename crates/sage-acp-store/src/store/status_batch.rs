use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use sage_acp_protocol::{
    contract::{SafeText, SageChatId, SageProjectId},
    intent::session_event::SessionSurface,
    lifecycle::{TurnState, TurnTerminalReason},
};

use super::{
    StoreError, StoredName, legacy_welcome,
    queries::{ChatStatus, TurnStatus},
    terminal_reason,
};

const SILENT_CHILD_MILLIS: i64 = 60 * 60 * 1_000;

const BATCH_STATUS_SQL: &str = concat!(
    "WITH requested(project_id, chat_id, excluded_turn) AS (
       SELECT json_extract(value, '$[0]'),
              json_extract(value, '$[1]'),
              COALESCE(json_extract(value, '$[2]'), '')
       FROM json_each(?1)
     )
     SELECT c.project_id, c.id, c.title,
            t.state, t.updated_at, t.created_at, t.terminal_at,
            t.id, t.session_id, t.runtime_epoch,
            CASE WHEN t.terminal_at IS NOT NULL THEN (
              SELECT MAX(e.runtime_epoch)
              FROM session_runtime_epochs e
              WHERE e.session_id = t.session_id
                AND e.state IN ('starting', 'running', 'terminating')
            ) END
     FROM requested r
     JOIN chats c ON c.project_id = r.project_id AND c.id = r.chat_id
     LEFT JOIN turns t ON t.id = (
       SELECT latest.id FROM turns latest
       WHERE latest.session_id = (
         SELECT s.id FROM agent_sessions s
         WHERE s.project_id = c.project_id AND s.chat_id = c.id
           AND EXISTS (
             SELECT 1 FROM turns present
             WHERE present.session_id = s.id AND present.id <> r.excluded_turn AND ",
    crate::store::turn_undo::visible_turn!("present.session_id", "present.id"),
    "      )
         ORDER BY s.ordinal DESC, s.id DESC LIMIT 1
       )
       AND latest.id <> r.excluded_turn AND ",
    crate::store::turn_undo::visible_turn!("latest.session_id", "latest.id"),
    "  ORDER BY latest.ordinal DESC, latest.id DESC LIMIT 1
     )"
);

struct RawStatusRow {
    project_id: String,
    chat_id: String,
    title: String,
    state: Option<String>,
    updated_at: Option<i64>,
    created_at: Option<i64>,
    terminal_at: Option<i64>,
    turn_id: Option<String>,
    session_id: Option<String>,
    runtime_epoch: Option<i64>,
    live_epoch: Option<i64>,
}

pub(super) type StatusBatch = (
    HashMap<(String, String), ChatStatus>,
    HashMap<String, String>,
);

/// Set-based batch status loader executing at most 5 SQL statements regardless of
/// batch size (2 statements for empty chats; 3-5 for populated chats).
/// Returns `(statuses_by_(project_id, chat_id), welcomes_by_chat_id)`.
pub(super) fn load_chat_statuses_in(
    connection: &Connection,
    chats: &[(&str, &str)],
) -> Result<StatusBatch, StoreError> {
    if chats.is_empty() {
        return Ok((HashMap::new(), HashMap::new()));
    }
    let mut seen_pairs = HashSet::with_capacity(chats.len());
    let mut unique_pairs: Vec<(&str, &str)> = Vec::with_capacity(chats.len());
    let mut unique_chat_ids: Vec<&str> = Vec::with_capacity(chats.len());
    let mut seen_chat_ids = HashSet::with_capacity(chats.len());
    for &(project_id, chat_id) in chats {
        if seen_pairs.insert((project_id, chat_id)) {
            unique_pairs.push((project_id, chat_id));
        }
        if seen_chat_ids.insert(chat_id) {
            unique_chat_ids.push(chat_id);
        }
    }

    // Statement 1: Batched legacy welcome detection.
    let welcomes = legacy_welcome::turn_ids_in(connection, &unique_chat_ids)?;

    // Statement 2: Batched chat titles + latest visible turn + conditional live epoch.
    let req_tuples: Vec<(&str, &str, &str)> = unique_pairs
        .iter()
        .map(|&(pid, cid)| {
            let excluded = welcomes.get(cid).map_or("", String::as_str);
            (pid, cid, excluded)
        })
        .collect();
    let req_json = serde_json::to_string(&req_tuples)
        .map_err(|_| StoreError::Corrupt("status batch request"))?;

    let mut raw_rows = Vec::with_capacity(unique_pairs.len());
    {
        let mut stmt = connection.prepare_cached(BATCH_STATUS_SQL)?;
        let mut rows = stmt.query([req_json])?;
        while let Some(row) = rows.next()? {
            raw_rows.push(RawStatusRow {
                project_id: row.get(0)?,
                chat_id: row.get(1)?,
                title: row.get(2)?,
                state: row.get(3)?,
                updated_at: row.get(4)?,
                created_at: row.get(5)?,
                terminal_at: row.get(6)?,
                turn_id: row.get(7)?,
                session_id: row.get(8)?,
                runtime_epoch: row.get(9)?,
                live_epoch: row.get(10)?,
            });
        }
    }

    // Statement 3 (conditional): Batched terminal reasons for chats with a visible turn.
    let reason_keys: Vec<(&str, &str, i64)> = raw_rows
        .iter()
        .filter_map(|row| {
            row.state.as_ref()?;
            Some((
                row.session_id.as_deref().unwrap_or_default(),
                row.turn_id.as_deref().unwrap_or_default(),
                row.runtime_epoch.unwrap_or_default(),
            ))
        })
        .collect();
    let reasons = terminal_reason::latest_kinds_batch(connection, &reason_keys)?;

    // Statements 4 & 5 (conditional): Background work checks ONLY for sessions
    // with a terminal latest turn AND an open runtime epoch.
    let live_candidates: Vec<(&str, &str, &str, u64)> = raw_rows
        .iter()
        .filter_map(|row| {
            row.terminal_at?;
            let epoch = row.live_epoch.and_then(|e| u64::try_from(e).ok())?;
            let session = row.session_id.as_deref()?;
            Some((
                row.project_id.as_str(),
                row.chat_id.as_str(),
                session,
                epoch,
            ))
        })
        .collect();
    let background_sessions = running_background_sessions_in(connection, &live_candidates)?;

    let mut statuses = HashMap::with_capacity(raw_rows.len());
    for row in raw_rows {
        let project_id =
            SageProjectId::parse(row.project_id).map_err(|_| StoreError::Corrupt("project id"))?;
        let chat_id = SageChatId::parse(row.chat_id).map_err(|_| StoreError::Corrupt("chat id"))?;
        let latest_turn = row
            .state
            .map(|state| {
                let state = TurnState::stored(&state)?;
                let turn = row.turn_id.as_deref().unwrap_or_default();
                let session = row.session_id.as_deref().unwrap_or_default();
                let runtime_epoch = row.runtime_epoch.unwrap_or_default();
                let terminal_reason = reasons
                    .get(&(session.to_owned(), turn.to_owned(), runtime_epoch))
                    .copied();
                Ok::<_, StoreError>(TurnStatus {
                    sign_in: state == TurnState::Failed
                        && terminal_reason == Some(TurnTerminalReason::AuthRequired),
                    interrupted_on_close: state == TurnState::Failed
                        && terminal_reason == Some(TurnTerminalReason::AppClosed),
                    terminal_reason,
                    background: row.terminal_at.is_some() && background_sessions.contains(session),
                    state,
                    updated_at: row
                        .updated_at
                        .ok_or(StoreError::Corrupt("turn timestamp"))?,
                    created_at: row
                        .created_at
                        .ok_or(StoreError::Corrupt("turn timestamp"))?,
                    terminal_at: row.terminal_at,
                })
            })
            .transpose()?;
        let key = (project_id.as_str().to_owned(), chat_id.as_str().to_owned());
        statuses.insert(
            key,
            ChatStatus {
                project_id,
                chat_id,
                title: SafeText::new("chatTitle", row.title)
                    .map_err(|_| StoreError::Corrupt("chat title"))?,
                latest_turn,
            },
        );
    }
    Ok((statuses, welcomes))
}

fn running_background_sessions_in(
    connection: &Connection,
    live: &[(&str, &str, &str, u64)],
) -> Result<HashSet<String>, StoreError> {
    if live.is_empty() {
        return Ok(HashSet::new());
    }
    let mut active = HashSet::new();
    let cutoff = sage_core::time::now_millis() - SILENT_CHILD_MILLIS;

    // Statement 4: Batched check for active recent child subagent turns.
    let child_tuples: Vec<(&str, &str, &str, i64)> = live
        .iter()
        .map(|&(p, c, s, e)| (p, c, s, e as i64))
        .collect();
    let child_json = serde_json::to_string(&child_tuples)
        .map_err(|_| StoreError::Corrupt("live epoch batch"))?;
    {
        let mut stmt = connection.prepare_cached(
            "WITH live(project_id, chat_id, session_id, runtime_epoch) AS (
               SELECT json_extract(value, '$[0]'),
                      json_extract(value, '$[1]'),
                      json_extract(value, '$[2]'),
                      CAST(json_extract(value, '$[3]') AS INTEGER)
               FROM json_each(?1)
             )
             SELECT DISTINCT l.session_id
             FROM live l
             JOIN acp_child_thread_states s
               ON s.project_id = l.project_id AND s.chat_id = l.chat_id
              AND s.session_id = l.session_id AND s.runtime_epoch = l.runtime_epoch
             JOIN acp_child_thread_owners o USING(native_child_thread_id)
             LEFT JOIN acp_child_thread_transcripts t USING(native_child_thread_id)
             WHERE s.state = 'running' AND COALESCE(t.updated_at, o.created_at) > ?2",
        )?;
        let mut rows = stmt.query(params![child_json, cutoff])?;
        while let Some(row) = rows.next()? {
            active.insert(row.get::<_, String>(0)?);
        }
    }

    // Statement 5: Batched surface check ONLY for live sessions not already matched above.
    let mut remaining_epochs: HashMap<&str, u64> = HashMap::new();
    let mut remaining_tuples: Vec<(&str, &str, &str)> = Vec::new();
    for &(p, c, s, e) in live {
        if !active.contains(s) && remaining_epochs.insert(s, e).is_none() {
            remaining_tuples.push((p, c, s));
        }
    }
    if remaining_tuples.is_empty() {
        return Ok(active);
    }
    let surf_json = serde_json::to_string(&remaining_tuples)
        .map_err(|_| StoreError::Corrupt("surface batch"))?;
    let mut stmt = connection.prepare_cached(
        "WITH live(project_id, chat_id, session_id) AS (
           SELECT json_extract(value, '$[0]'),
                  json_extract(value, '$[1]'),
                  json_extract(value, '$[2]')
           FROM json_each(?1)
         )
         SELECT sf.session_id, sf.surface_json
         FROM live l
         JOIN acp_session_surfaces sf
           ON sf.project_id = l.project_id
          AND sf.chat_id = l.chat_id
          AND sf.session_id = l.session_id",
    )?;
    let mut rows = stmt.query([surf_json])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let json: String = row.get(1)?;
        let Some(&epoch) = remaining_epochs.get(session_id.as_str()) else {
            continue;
        };
        let Ok(surface) = serde_json::from_str::<SessionSurface>(&json) else {
            continue;
        };
        if !surface.is_bounded() {
            continue;
        }
        let view = surface.view(Some(epoch));
        if view.activities.iter().any(|activity| {
            !activity.state.is_terminal()
                && (activity.kind.as_str() == "backgroundTask"
                    || (activity.kind.as_str() == "subagent" && activity.stoppable))
        }) {
            active.insert(session_id);
        }
    }
    Ok(active)
}
