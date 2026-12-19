use rusqlite::{OptionalExtension, params};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};

use super::{SubthreadState, WaitReason};

#[derive(Debug, Clone)]
pub struct TransitionRequest<'a> {
    pub project_id: &'a str,
    pub child_chat_id: &'a str,
    pub allowed_from: &'a [SubthreadState],
    pub to_state: SubthreadState,
    pub state_reason: Option<&'a str>,
    pub wait_reason: Option<WaitReason>,
    pub increment_settle_generation: bool,
    pub progress_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionOutcome {
    pub applied: bool,
    pub settle_generation: i64,
    pub parent_chat_id: Option<String>,
    pub root_chat_id: Option<String>,
}

pub fn transition_subthread_state(
    database: &Database,
    request: TransitionRequest<'_>,
) -> AppResult<TransitionOutcome> {
    if request.allowed_from.is_empty() {
        return Ok(TransitionOutcome {
            applied: false,
            settle_generation: 0,
            parent_chat_id: None,
            root_chat_id: None,
        });
    }
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let current: Option<(String, i64, String, String)> = tx
        .query_row(
            "SELECT lifecycle, settle_generation, parent_chat_id, root_chat_id
             FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2",
            params![request.project_id, request.child_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .db()?;
    let Some((current_lifecycle, current_gen, parent_chat_id, root_chat_id)) = current else {
        return Ok(TransitionOutcome {
            applied: false,
            settle_generation: 0,
            parent_chat_id: None,
            root_chat_id: None,
        });
    };
    let current_state = SubthreadState::parse(&current_lifecycle);
    if !current_state.is_some_and(|state| request.allowed_from.contains(&state)) {
        return Ok(TransitionOutcome {
            applied: false,
            settle_generation: current_gen,
            parent_chat_id: Some(parent_chat_id),
            root_chat_id: Some(root_chat_id),
        });
    }
    let gen_inc: i64 = i64::from(request.increment_settle_generation);
    let clear_prompt = request.to_state != SubthreadState::Queued;
    let rows = tx
        .execute(
            "UPDATE delegated_subthreads
             SET lifecycle=?3,
                 state_reason=?4,
                 wait_reason=?5,
                 settle_generation=settle_generation+?6,
                 initial_prompt=CASE WHEN ?7 THEN NULL ELSE initial_prompt END,
                 last_progress_at=COALESCE(?8, last_progress_at),
                 updated_at=?9
             WHERE project_id=?1 AND child_chat_id=?2 AND lifecycle=?10",
            params![
                request.project_id,
                request.child_chat_id,
                request.to_state.as_str(),
                request.state_reason,
                request.wait_reason.map(WaitReason::as_str),
                gen_inc,
                clear_prompt,
                request.progress_at_ms,
                now,
                current_lifecycle,
            ],
        )
        .db()?;
    tx.commit().db()?;
    Ok(TransitionOutcome {
        applied: rows == 1,
        settle_generation: if rows == 1 {
            current_gen + gen_inc
        } else {
            current_gen
        },
        parent_chat_id: Some(parent_chat_id),
        root_chat_id: Some(root_chat_id),
    })
}

pub fn acknowledge_subthread_generation(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
    generation: i64,
) -> AppResult<i64> {
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    tx.execute(
        "UPDATE delegated_subthreads
         SET acked_generation = MIN(settle_generation, MAX(acked_generation, ?3)),
             updated_at = ?4
         WHERE project_id=?1 AND child_chat_id=?2",
        params![project_id, child_chat_id, generation.max(0), now_millis()],
    )
    .db()?;
    let acked: i64 = tx
        .query_row(
            "SELECT acked_generation FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, child_chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .unwrap_or(0);
    tx.commit().db()?;
    Ok(acked)
}

pub fn flush_last_progress_at(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
    progress_at_ms: i64,
) -> AppResult<()> {
    database
        .write_connection()?
        .execute(
            "UPDATE delegated_subthreads
             SET last_progress_at = MAX(COALESCE(last_progress_at, 0), ?3)
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, child_chat_id, progress_at_ms],
        )
        .db()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelSubthreadOutcome {
    pub already_settled: bool,
    pub cancelled_ids: Vec<String>,
}

pub fn cancel_subthread_cascade(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
    reason: &str,
    cascade: bool,
    notify_parent: bool,
) -> AppResult<Option<CancelSubthreadOutcome>> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let target_state: Option<String> = tx
        .query_row(
            "SELECT lifecycle FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2 AND child_chat_id=?3",
            params![project_id, parent_chat_id, child_chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    let Some(lifecycle) = target_state else {
        return Ok(None);
    };
    if SubthreadState::parse(&lifecycle).is_some_and(SubthreadState::is_settled) {
        return Ok(Some(CancelSubthreadOutcome {
            already_settled: true,
            cancelled_ids: Vec::new(),
        }));
    }

    let mut to_cancel = vec![child_chat_id.to_owned()];
    if cascade {
        let mut stmt = tx
            .prepare(
                "SELECT child_chat_id FROM delegated_subthreads
                 WHERE project_id=?1 AND parent_chat_id=?2
                   AND lifecycle IN ('queued','starting','running','waiting')
                 LIMIT 64",
            )
            .db()?;
        let descendants: Vec<String> = stmt
            .query_map(params![project_id, child_chat_id], |row| {
                row.get::<_, String>(0)
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        to_cancel.extend(descendants);
    }

    let gen_inc: i64 = i64::from(notify_parent);
    let mut cancelled_ids = Vec::with_capacity(to_cancel.len());
    for id in to_cancel {
        let updated = tx
            .execute(
                "UPDATE delegated_subthreads
                 SET lifecycle='cancelled',
                     state_reason=?3,
                     wait_reason=NULL,
                     initial_prompt=NULL,
                     settle_generation=settle_generation+?4,
                     updated_at=?5
                 WHERE project_id=?1 AND child_chat_id=?2
                   AND lifecycle IN ('queued','starting','running','waiting')",
                params![project_id, id, reason, gen_inc, now],
            )
            .db()?;
        if updated == 1 {
            cancelled_ids.push(id);
        }
    }
    tx.commit().db()?;
    Ok(Some(CancelSubthreadOutcome {
        already_settled: false,
        cancelled_ids,
    }))
}

pub fn cancel_descendants_in_store(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    reason: &str,
) -> AppResult<Vec<String>> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let ids: Vec<String> = {
        let mut stmt = tx
            .prepare(
                "SELECT child_chat_id FROM delegated_subthreads
                 WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
                   AND lifecycle IN ('queued','starting','running','waiting')
                 LIMIT 64",
            )
            .db()?;
        stmt.query_map(params![project_id, parent_chat_id], |row| {
            row.get::<_, String>(0)
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?
    };
    let mut cancelled = Vec::with_capacity(ids.len());
    for id in ids {
        let rows = tx
            .execute(
                "UPDATE delegated_subthreads
                 SET lifecycle='cancelled', state_reason=?3, wait_reason=NULL,
                     initial_prompt=NULL, updated_at=?4
                 WHERE project_id=?1 AND child_chat_id=?2
                   AND lifecycle IN ('queued','starting','running','waiting')",
                params![project_id, id, reason, now],
            )
            .db()?;
        if rows == 1 {
            cancelled.push(id);
        }
    }
    tx.commit().db()?;
    Ok(cancelled)
}

pub fn mark_descendants_orphaned(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    reason: &str,
) -> AppResult<Vec<String>> {
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let ids: Vec<String> = {
        let mut stmt = tx
            .prepare(
                "SELECT child_chat_id FROM delegated_subthreads
                 WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
                   AND lifecycle <> 'orphaned'
                 LIMIT 64",
            )
            .db()?;
        stmt.query_map(params![project_id, parent_chat_id], |row| {
            row.get::<_, String>(0)
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?
    };
    let mut orphaned = Vec::with_capacity(ids.len());
    for id in ids {
        let rows = tx
            .execute(
                "UPDATE delegated_subthreads
                 SET lifecycle='orphaned', state_reason=?3, wait_reason=NULL,
                     offered_wake_id=NULL, initial_prompt=NULL, updated_at=?4
                 WHERE project_id=?1 AND child_chat_id=?2 AND lifecycle <> 'orphaned'",
                params![project_id, id, reason, now],
            )
            .db()?;
        if rows == 1 {
            orphaned.push(id);
        }
    }
    tx.commit().db()?;
    Ok(orphaned)
}
