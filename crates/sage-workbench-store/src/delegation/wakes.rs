use rusqlite::{Connection, Result, Row, params};
use sage_acp_core::chat_display_title;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt, query::Query};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::named::Named;

use super::{
    MAX_WAKES_PER_ROOT_LIFETIME, MAX_WAKES_PER_ROOT_ROWS, SubthreadState, WaitReason,
    WakeDeliveryMode,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildGenerationRef {
    pub child_chat_id: String,
    pub generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWakeChild {
    pub child_chat_id: String,
    pub root_chat_id: String,
    pub title: String,
    pub binding_id: Option<String>,
    pub model_id: Option<String>,
    pub state: SubthreadState,
    pub wait_reason: Option<WaitReason>,
    pub settle_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedWakeRecord {
    pub wake_id: String,
    pub root_chat_id: String,
    pub wake_number: i64,
    pub children: Vec<ChildGenerationRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferWakeOutcome {
    Offered { wake_id: String, wake_number: i64 },
    Capped { wake_id: String, wake_number: i64 },
}

pub fn collect_pending_wake_children(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    limit: usize,
) -> AppResult<Vec<PendingWakeChild>> {
    database.connection().rows(
        "SELECT d.child_chat_id, d.root_chat_id, c.title,
                COALESCE(s.binding_id, d.requested_binding_id),
                COALESCE(s.model_id, d.requested_model_id),
                d.lifecycle, d.wait_reason, d.settle_generation
         FROM delegated_subthreads d
         JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
         LEFT JOIN chat_session_heads h
           ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
         LEFT JOIN agent_sessions s ON s.id = h.session_id
         WHERE d.project_id=?1 AND d.parent_chat_id=?2
           AND d.wake_mode='always' AND d.lifecycle <> 'orphaned'
           AND d.notified_generation < d.settle_generation AND d.offered_wake_id IS NULL
         ORDER BY d.updated_at ASC LIMIT ?3",
        params![project_id, parent_chat_id, limit.min(8) as i64],
        |row| {
            Ok(PendingWakeChild {
                child_chat_id: row.get(0)?,
                root_chat_id: row.get(1)?,
                title: chat_display_title(&row.get::<_, String>(2)?).to_owned(),
                binding_id: row.get(3)?,
                model_id: row.get(4)?,
                state: row.get::<_, Named<_>>(5)?.0,
                wait_reason: row.get::<_, Named<_>>(6)?.0,
                settle_generation: row.get(7)?,
            })
        },
    )
}

pub fn offer_wake(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    root_chat_id: &str,
    children: &[ChildGenerationRef],
    initial_mode: WakeDeliveryMode,
    reoffer_of: Option<&str>,
) -> AppResult<OfferWakeOutcome> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let next_number: Option<i64> = tx.maybe(
        "INSERT INTO delegation_root_counters(project_id, root_chat_id, wake_count, updated_at)
         VALUES (?1, ?2, 1, ?3)
         ON CONFLICT(project_id, root_chat_id)
         DO UPDATE SET wake_count = wake_count + 1, updated_at = ?3 WHERE wake_count < ?4
         RETURNING wake_count",
        params![project_id, root_chat_id, now, MAX_WAKES_PER_ROOT_LIFETIME],
        |row| row.get(0),
    )?;
    let capped = next_number.is_none();
    let wake_number = next_number.unwrap_or(MAX_WAKES_PER_ROOT_LIFETIME);
    let already_capped: Option<(String, String)> = if capped {
        tx.maybe(
            "SELECT wake_id, child_generations_json FROM delegation_wakes
             WHERE project_id=?1 AND parent_chat_id=?2 AND mode='capped' AND state='offered'
             ORDER BY created_at DESC LIMIT 1",
            params![project_id, parent_chat_id],
            |row| row.try_into(),
        )?
    } else {
        None
    };

    let wake_id = if let Some((wake_id, waiting)) = already_capped {
        tx.run(
            "UPDATE delegation_wakes
             SET child_generations_json=?2, wake_number=?3, updated_at=?4 WHERE wake_id=?1",
            params![
                wake_id,
                merge_generations(&waiting, children),
                wake_number,
                now
            ],
        )?;
        wake_id
    } else {
        let wake_id = format!("wake-{}", Uuid::new_v4());
        let mode = if capped {
            WakeDeliveryMode::Capped
        } else {
            initial_mode
        };
        tx.run(
            "INSERT INTO delegation_wakes(
               wake_id, project_id, parent_chat_id, root_chat_id, wake_number,
               child_generations_json, mode, state, reoffer_of, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,'offered',?8,?9,?9)",
            params![
                wake_id,
                project_id,
                parent_chat_id,
                root_chat_id,
                wake_number,
                write_generations(children),
                mode.as_str(),
                reoffer_of,
                now
            ],
        )?;
        for child in children.iter().filter(|_| !capped) {
            tx.run(
                "UPDATE delegated_subthreads SET offered_wake_id=?3, updated_at=?4
                 WHERE project_id=?1 AND child_chat_id=?2",
                params![project_id, child.child_chat_id, wake_id, now],
            )?;
        }
        wake_id
    };

    tx.run(
        "DELETE FROM delegation_wakes
         WHERE project_id=?1 AND root_chat_id=?2 AND rowid NOT IN (
           SELECT rowid FROM delegation_wakes WHERE project_id=?1 AND root_chat_id=?2
           ORDER BY created_at DESC, rowid DESC LIMIT ?3)",
        params![project_id, root_chat_id, MAX_WAKES_PER_ROOT_ROWS],
    )?;
    tx.commit().db()?;

    Ok(if capped {
        OfferWakeOutcome::Capped {
            wake_id,
            wake_number,
        }
    } else {
        OfferWakeOutcome::Offered {
            wake_id,
            wake_number,
        }
    })
}

fn merge_generations(waiting: &str, incoming: &[ChildGenerationRef]) -> String {
    let mut merged = read_generations(waiting);
    for child in incoming {
        match merged
            .iter_mut()
            .find(|known| known.child_chat_id == child.child_chat_id)
        {
            Some(known) => known.generation = known.generation.max(child.generation),
            None => merged.push(child.clone()),
        }
    }
    write_generations(&merged)
}

fn write_generations(children: &[ChildGenerationRef]) -> String {
    serde_json::to_string(children).unwrap_or_else(|_| "[]".into())
}

pub(super) fn read_generations(json: &str) -> Vec<ChildGenerationRef> {
    serde_json::from_str(json).unwrap_or_default()
}

pub(super) fn notify_children(
    connection: &Connection,
    project_id: &str,
    children: &[ChildGenerationRef],
    wake_id: Option<&str>,
) -> AppResult<()> {
    for child in children {
        connection.run(
            "UPDATE delegated_subthreads
             SET notified_generation = MIN(settle_generation, MAX(notified_generation, ?3)),
                 offered_wake_id = NULLIF(offered_wake_id, ?4), updated_at = ?5
             WHERE project_id=?1 AND child_chat_id=?2",
            params![
                project_id,
                child.child_chat_id,
                child.generation,
                wake_id,
                now_millis()
            ],
        )?;
    }
    Ok(())
}

pub(super) fn accept_wake(
    connection: &Connection,
    wake_id: &str,
    mode: Option<WakeDeliveryMode>,
) -> AppResult<()> {
    let accepted: Option<(String, String)> = connection.maybe(
        "UPDATE delegation_wakes SET state='accepted', mode=COALESCE(?2, mode), updated_at=?3
         WHERE wake_id=?1 RETURNING project_id, child_generations_json",
        params![wake_id, mode.map(WakeDeliveryMode::as_str), now_millis()],
        |row| row.try_into(),
    )?;
    accepted.map_or(Ok(()), |(project_id, children)| {
        notify_children(
            connection,
            &project_id,
            &read_generations(&children),
            Some(wake_id),
        )
    })
}

pub(super) fn lose_wake(connection: &Connection, wake_id: &str) -> AppResult<()> {
    let now = now_millis();
    connection.run(
        "UPDATE delegation_wakes SET state='lost', updated_at=?2 WHERE wake_id=?1",
        params![wake_id, now],
    )?;
    connection.run(
        "UPDATE delegated_subthreads SET offered_wake_id=NULL, updated_at=?2
         WHERE offered_wake_id=?1",
        params![wake_id, now],
    )?;
    Ok(())
}

pub fn mark_wake_accepted(
    database: &Database,
    wake_id: &str,
    mode: WakeDeliveryMode,
) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    accept_wake(&tx, wake_id, Some(mode))?;
    tx.commit().db()
}

pub fn mark_wake_deferred(database: &Database, wake_id: &str) -> AppResult<()> {
    database.write_connection()?.run(
        "UPDATE delegation_wakes SET mode='deferred', state='offered', updated_at=?2
         WHERE wake_id=?1",
        params![wake_id, now_millis()],
    )?;
    Ok(())
}

pub fn mark_wake_lost(database: &Database, wake_id: &str) -> AppResult<()> {
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    lose_wake(&tx, wake_id)?;
    tx.commit().db()
}

fn read_offered_wake(row: &Row<'_>) -> Result<OfferedWakeRecord> {
    Ok(OfferedWakeRecord {
        wake_id: row.get(0)?,
        root_chat_id: row.get(1)?,
        wake_number: row.get(2)?,
        children: read_generations(&row.get::<_, String>(3)?),
    })
}

pub fn load_deferred_wake(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Option<OfferedWakeRecord>> {
    database.connection().maybe(
        "SELECT wake_id, root_chat_id, wake_number, child_generations_json FROM delegation_wakes
         WHERE project_id=?1 AND parent_chat_id=?2 AND state='offered' AND mode='deferred'
         ORDER BY created_at ASC LIMIT 1",
        params![project_id, parent_chat_id],
        read_offered_wake,
    )
}

pub fn find_lost_reofferable_wake(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Option<OfferedWakeRecord>> {
    let connection = database.connection();
    let lost = connection.maybe(
        "SELECT w.wake_id, w.root_chat_id, w.wake_number, w.child_generations_json
         FROM delegation_wakes w
         JOIN turns t ON t.project_id = w.project_id AND t.chat_id = w.parent_chat_id
           AND t.client_intent_id = w.wake_id
         WHERE w.project_id=?1 AND w.parent_chat_id=?2
           AND w.state='accepted' AND w.reoffer_of IS NULL
           AND t.state IN ('failed', 'deliveryUnknown')
           AND NOT EXISTS(SELECT 1 FROM delegation_wakes r WHERE r.reoffer_of = w.wake_id)
         ORDER BY w.created_at DESC LIMIT 1",
        params![project_id, parent_chat_id],
        read_offered_wake,
    )?;
    let Some(mut lost) = lost else {
        return Ok(None);
    };
    let mut unread = Vec::new();
    for child in lost.children {
        let is_unread: bool = connection.one(
            "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2 AND lifecycle <> 'orphaned'
               AND acked_generation < ?3)",
            params![project_id, child.child_chat_id, child.generation],
            |row| row.get(0),
        )?;
        if is_unread {
            unread.push(child);
        }
    }
    lost.children = unread;
    Ok((!lost.children.is_empty()).then_some(lost))
}
