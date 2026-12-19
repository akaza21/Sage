use rusqlite::{OptionalExtension, params};
use sage_acp_core::chat_display_title;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
    pub project_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub wake_number: i64,
    pub children: Vec<ChildGenerationRef>,
    pub mode: WakeDeliveryMode,
    pub reoffer_of: Option<String>,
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
    let connection = database.connection();
    let mut stmt = connection
        .prepare(
            "SELECT d.child_chat_id, d.root_chat_id, c.title,
                    COALESCE(h_sess.binding_id, d.requested_binding_id),
                    COALESCE(h_sess.model_id, d.requested_model_id),
                    d.lifecycle, d.wait_reason, d.settle_generation
             FROM delegated_subthreads d
             JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
             LEFT JOIN chat_session_heads h ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
             LEFT JOIN agent_sessions h_sess ON h_sess.id = h.session_id
             WHERE d.project_id=?1 AND d.parent_chat_id=?2
               AND d.wake_mode='always'
               AND d.lifecycle <> 'orphaned'
               AND d.notified_generation < d.settle_generation
               AND d.offered_wake_id IS NULL
             ORDER BY d.updated_at ASC LIMIT ?3",
        )
        .db()?;
    let rows = stmt
        .query_map(
            params![project_id, parent_chat_id, limit.min(8) as i64],
            |row| {
                let stored_title: String = row.get(2)?;
                let lifecycle: String = row.get(5)?;
                let wait_raw: Option<String> = row.get(6)?;
                Ok(PendingWakeChild {
                    child_chat_id: row.get(0)?,
                    root_chat_id: row.get(1)?,
                    title: chat_display_title(&stored_title).to_owned(),
                    binding_id: row.get(3)?,
                    model_id: row.get(4)?,
                    state: SubthreadState::parse(&lifecycle).unwrap_or(SubthreadState::Failed),
                    wait_reason: wait_raw.as_deref().and_then(WaitReason::parse),
                    settle_generation: row.get(7)?,
                })
            },
        )
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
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
    let wake_id = format!("wake-{}", Uuid::new_v4());
    let children_json = serde_json::to_string(children).unwrap_or_else(|_| "[]".into());
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;

    let current_count: i64 = tx
        .query_row(
            "SELECT wake_count FROM delegation_root_counters
             WHERE project_id=?1 AND root_chat_id=?2",
            params![project_id, root_chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .unwrap_or(0);

    let (mode, wake_number, capped) = if current_count >= MAX_WAKES_PER_ROOT_LIFETIME {
        (WakeDeliveryMode::Capped, current_count, true)
    } else {
        let next = current_count + 1;
        tx.execute(
            "INSERT INTO delegation_root_counters(project_id, root_chat_id, wake_count, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(project_id, root_chat_id)
             DO UPDATE SET wake_count = ?3, updated_at = ?4",
            params![project_id, root_chat_id, next, now],
        )
        .db()?;
        (initial_mode, next, false)
    };

    let existing_capped: Option<(String, String)> = if capped {
        tx.query_row(
            "SELECT wake_id, child_generations_json FROM delegation_wakes
             WHERE project_id=?1 AND parent_chat_id=?2 AND mode='capped' AND state='offered'
             ORDER BY created_at DESC LIMIT 1",
            params![project_id, parent_chat_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?
    } else {
        None
    };

    let wake_id = if let Some((existing_id, existing_json)) = existing_capped {
        let merged_json = merge_generations_json(&existing_json, children);
        tx.execute(
            "UPDATE delegation_wakes SET child_generations_json=?2, wake_number=?3, updated_at=?4 WHERE wake_id=?1",
            params![existing_id, merged_json, wake_number, now],
        )
        .db()?;
        existing_id
    } else {
        tx.execute(
            "INSERT INTO delegation_wakes(wake_id, project_id, parent_chat_id, root_chat_id, wake_number, child_generations_json, mode, state, reoffer_of, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,'offered',?8,?9,?9)",
            params![wake_id, project_id, parent_chat_id, root_chat_id, wake_number, children_json, mode.as_str(), reoffer_of, now],
        )
        .db()?;
        for item in children.iter().filter(|_| !capped) {
            tx.execute(
                "UPDATE delegated_subthreads SET offered_wake_id=?3, updated_at=?4 WHERE project_id=?1 AND child_chat_id=?2",
                params![project_id, item.child_chat_id, wake_id, now],
            )
            .db()?;
        }
        wake_id
    };

    tx.execute(
        "DELETE FROM delegation_wakes WHERE project_id=?1 AND root_chat_id=?2
           AND rowid NOT IN (SELECT rowid FROM delegation_wakes WHERE project_id=?1 AND root_chat_id=?2 ORDER BY created_at DESC, rowid DESC LIMIT ?3)",
        params![project_id, root_chat_id, MAX_WAKES_PER_ROOT_ROWS],
    )
    .db()?;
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

fn merge_generations_json(existing_json: &str, incoming: &[ChildGenerationRef]) -> String {
    let mut merged: Vec<ChildGenerationRef> =
        serde_json::from_str(existing_json).unwrap_or_default();
    for item in incoming {
        if let Some(prev) = merged
            .iter_mut()
            .find(|c| c.child_chat_id == item.child_chat_id)
        {
            prev.generation = prev.generation.max(item.generation);
        } else {
            merged.push(item.clone());
        }
    }
    serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into())
}

pub fn mark_wake_accepted(
    database: &Database,
    wake_id: &str,
    mode: WakeDeliveryMode,
) -> AppResult<()> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT project_id, child_generations_json FROM delegation_wakes WHERE wake_id=?1",
            [wake_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?;
    let Some((project_id, json)) = row else {
        return Ok(());
    };
    tx.execute(
        "UPDATE delegation_wakes SET state='accepted', mode=?2, updated_at=?3 WHERE wake_id=?1",
        params![wake_id, mode.as_str(), now],
    )
    .db()?;
    let children: Vec<ChildGenerationRef> = serde_json::from_str(&json).unwrap_or_default();
    for item in children {
        tx.execute(
            "UPDATE delegated_subthreads
             SET notified_generation = MIN(settle_generation, MAX(notified_generation, ?3)),
                 offered_wake_id = CASE WHEN offered_wake_id = ?4 THEN NULL ELSE offered_wake_id END,
                 updated_at = ?5
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, item.child_chat_id, item.generation, wake_id, now],
        )
        .db()?;
    }
    tx.commit().db()?;
    Ok(())
}

pub fn mark_wake_deferred(database: &Database, wake_id: &str) -> AppResult<()> {
    database
        .write_connection()?
        .execute(
            "UPDATE delegation_wakes SET mode='deferred', state='offered', updated_at=?2 WHERE wake_id=?1",
            params![wake_id, now_millis()],
        )
        .db()?;
    Ok(())
}

pub fn mark_wake_lost(database: &Database, wake_id: &str) -> AppResult<()> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    tx.execute(
        "UPDATE delegation_wakes SET state='lost', updated_at=?2 WHERE wake_id=?1",
        params![wake_id, now],
    )
    .db()?;
    tx.execute(
        "UPDATE delegated_subthreads SET offered_wake_id=NULL, updated_at=?2 WHERE offered_wake_id=?1",
        params![wake_id, now],
    )
    .db()?;
    tx.commit().db()?;
    Ok(())
}

pub fn load_deferred_wake(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Option<OfferedWakeRecord>> {
    let row: Option<(String, String, i64, String, Option<String>)> = database
        .connection()
        .query_row(
            "SELECT wake_id, root_chat_id, wake_number, child_generations_json, reoffer_of
             FROM delegation_wakes
             WHERE project_id=?1 AND parent_chat_id=?2
               AND state='offered' AND mode='deferred'
             ORDER BY created_at ASC LIMIT 1",
            params![project_id, parent_chat_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .db()?;
    Ok(row.map(
        |(wake_id, root_chat_id, wake_number, json, reoffer_of)| OfferedWakeRecord {
            wake_id,
            project_id: project_id.to_owned(),
            parent_chat_id: parent_chat_id.to_owned(),
            root_chat_id,
            wake_number,
            children: serde_json::from_str(&json).unwrap_or_default(),
            mode: WakeDeliveryMode::Deferred,
            reoffer_of,
        },
    ))
}

pub fn find_lost_reofferable_wake(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Option<OfferedWakeRecord>> {
    let connection = database.connection();
    let row: Option<(String, String, i64, String)> = connection
        .query_row(
            "SELECT w.wake_id, w.root_chat_id, w.wake_number, w.child_generations_json
             FROM delegation_wakes w
             JOIN turns t ON t.project_id = w.project_id
               AND t.chat_id = w.parent_chat_id
               AND t.client_intent_id = w.wake_id
             WHERE w.project_id=?1 AND w.parent_chat_id=?2
               AND w.state='accepted'
               AND w.reoffer_of IS NULL
               AND t.state IN ('failed', 'deliveryUnknown')
               AND NOT EXISTS(SELECT 1 FROM delegation_wakes r WHERE r.reoffer_of = w.wake_id)
             ORDER BY w.created_at DESC LIMIT 1",
            params![project_id, parent_chat_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .db()?;
    let Some((wake_id, root_chat_id, wake_number, json)) = row else {
        return Ok(None);
    };
    let children: Vec<ChildGenerationRef> = serde_json::from_str(&json).unwrap_or_default();
    let mut unacked = Vec::new();
    for item in children {
        let acked: i64 = connection
            .query_row(
                "SELECT acked_generation FROM delegated_subthreads
                 WHERE project_id=?1 AND child_chat_id=?2 AND lifecycle <> 'orphaned'",
                params![project_id, item.child_chat_id],
                |r| r.get(0),
            )
            .optional()
            .db()?
            .unwrap_or(item.generation);
        if acked < item.generation {
            unacked.push(item);
        }
    }
    if unacked.is_empty() {
        return Ok(None);
    }
    Ok(Some(OfferedWakeRecord {
        wake_id,
        project_id: project_id.to_owned(),
        parent_chat_id: parent_chat_id.to_owned(),
        root_chat_id,
        wake_number,
        children: unacked,
        mode: WakeDeliveryMode::StartedTurn,
        reoffer_of: None,
    }))
}

pub fn take_pending_attached_updates(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Vec<PendingWakeChild>> {
    let has_capped: bool = database
        .connection()
        .query_row(
            "SELECT EXISTS(
               SELECT 1 FROM delegation_wakes
               WHERE project_id=?1 AND parent_chat_id=?2
                 AND mode='capped' AND state='offered'
             )",
            params![project_id, parent_chat_id],
            |r| r.get(0),
        )
        .db()?;
    if !has_capped {
        return Ok(Vec::new());
    }
    let pending = collect_pending_wake_children(database, project_id, parent_chat_id, 8)?;
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    for item in &pending {
        tx.execute(
            "UPDATE delegated_subthreads
             SET notified_generation = settle_generation, updated_at = ?3
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, item.child_chat_id, now],
        )
        .db()?;
    }
    tx.execute(
        "UPDATE delegation_wakes
         SET state='accepted', updated_at=?3
         WHERE project_id=?1 AND parent_chat_id=?2 AND mode='capped' AND state='offered'",
        params![project_id, parent_chat_id, now],
    )
    .db()?;
    tx.commit().db()?;
    Ok(pending)
}
