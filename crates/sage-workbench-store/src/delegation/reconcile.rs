use rusqlite::{OptionalExtension, Transaction, params};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};

use super::wakes::ChildGenerationRef;

const RECONCILE_BATCH_SIZE: i64 = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedispatchChild {
    pub project_id: String,
    pub child_chat_id: String,
    pub initial_prompt: String,
    pub access_mode: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub failed_app_closed: Vec<String>,
    pub cancelled_unapproved: Vec<String>,
    pub redispatch_queued: Vec<RedispatchChild>,
    pub orphaned: Vec<String>,
    pub accepted_from_turn_h1: Vec<String>,
    pub reset_offered_wakes: Vec<String>,
}

struct ActiveRow {
    project_id: String,
    child_id: String,
    lifecycle: String,
    wait_reason: Option<String>,
    initial_prompt: Option<String>,
    access_mode: String,
    parent_binding: Option<String>,
}

pub fn reconcile_delegation_on_startup(
    database: &Database,
    is_binding_missing: impl Fn(&str) -> bool,
) -> AppResult<ReconcileReport> {
    let now = now_millis();
    let mut report = ReconcileReport::default();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;

    reconcile_offered_wakes(&tx, now, &mut report)?;
    reconcile_active_children(&tx, now, &is_binding_missing, &mut report)?;
    let _ = reconcile_missing_parent_bindings(&tx, now, &is_binding_missing, &mut report)?;

    tx.commit().db()?;
    Ok(report)
}

/// Marks delegated subthreads whose parent binding is confirmed missing as `orphaned`
/// (`bindingMissing`), leaving children of available bindings, their pending approval cards,
/// active turns, and offered wakes untouched (`RC1`/`RC2`). Returns
/// `(project_id, parent_chat_id, child_chat_id)` for each newly orphaned row so the supervisor
/// can cancel any in-flight child turn, untrack watchdogs, and clear durable queued prompts.
pub fn reconcile_missing_delegation_parent_bindings(
    database: &Database,
    is_binding_missing: impl Fn(&str) -> bool,
) -> AppResult<Vec<(String, String, String)>> {
    let now = now_millis();
    let mut report = ReconcileReport::default();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let orphaned = reconcile_missing_parent_bindings(&tx, now, &is_binding_missing, &mut report)?;
    tx.commit().db()?;
    Ok(orphaned)
}

fn reconcile_offered_wakes(
    tx: &Transaction<'_>,
    now: i64,
    report: &mut ReconcileReport,
) -> AppResult<()> {
    let mut last_wake_id = String::new();
    loop {
        let offered: Vec<(String, String, String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT wake_id, project_id, parent_chat_id, child_generations_json
                     FROM delegation_wakes
                     WHERE state='offered' AND mode <> 'capped' AND wake_id > ?1
                     ORDER BY wake_id ASC LIMIT ?2",
                )
                .db()?;
            stmt.query_map(params![last_wake_id, RECONCILE_BATCH_SIZE], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
        };
        if offered.is_empty() {
            return Ok(());
        }
        for (wake_id, project_id, parent_chat_id, json) in offered {
            last_wake_id = wake_id.clone();
            let children: Vec<ChildGenerationRef> = serde_json::from_str(&json).unwrap_or_default();
            let turn_state: Option<String> = tx
                .query_row(
                    "SELECT state FROM turns
                     WHERE project_id=?1 AND chat_id=?2 AND client_intent_id=?3
                     LIMIT 1",
                    params![project_id, parent_chat_id, wake_id],
                    |r| r.get(0),
                )
                .optional()
                .db()?;
            let all_acked = !children.is_empty()
                && children.iter().all(|c| {
                    tx.query_row(
                        "SELECT acked_generation FROM delegated_subthreads
                         WHERE project_id=?1 AND child_chat_id=?2",
                        params![project_id, c.child_chat_id],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .is_some_and(|acked| acked >= c.generation)
                });
            let turn_accepted = turn_state
                .as_deref()
                .is_some_and(|s| !matches!(s, "failed" | "deliveryUnknown"));

            if turn_accepted || all_acked {
                tx.execute(
                    "UPDATE delegation_wakes SET state='accepted', updated_at=?2 WHERE wake_id=?1",
                    params![wake_id, now],
                )
                .db()?;
                for item in &children {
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
                report.accepted_from_turn_h1.push(wake_id);
            } else {
                tx.execute(
                    "UPDATE delegation_wakes SET state='lost', updated_at=?2 WHERE wake_id=?1",
                    params![wake_id, now],
                )
                .db()?;
                tx.execute(
                    "UPDATE delegated_subthreads
                     SET offered_wake_id=NULL, updated_at=?2
                     WHERE offered_wake_id=?1",
                    params![wake_id, now],
                )
                .db()?;
                report.reset_offered_wakes.push(wake_id);
            }
        }
    }
}

fn reconcile_active_children(
    tx: &Transaction<'_>,
    now: i64,
    is_binding_missing: &impl Fn(&str) -> bool,
    report: &mut ReconcileReport,
) -> AppResult<()> {
    let mut last_child_id = String::new();
    loop {
        let rows: Vec<ActiveRow> = {
            let mut stmt = tx
                .prepare(
                    "SELECT d.project_id, d.child_chat_id, d.lifecycle, d.wait_reason,
                            d.initial_prompt, d.access_mode, p_sess.binding_id
                     FROM delegated_subthreads d
                     LEFT JOIN chat_session_heads p_head
                       ON p_head.project_id = d.project_id AND p_head.chat_id = d.parent_chat_id
                     LEFT JOIN agent_sessions p_sess ON p_sess.id = p_head.session_id
                     WHERE d.lifecycle IN ('queued','starting','running','waiting')
                       AND d.child_chat_id > ?1
                     ORDER BY d.child_chat_id ASC LIMIT ?2",
                )
                .db()?;
            stmt.query_map(params![last_child_id, RECONCILE_BATCH_SIZE], |r| {
                Ok(ActiveRow {
                    project_id: r.get(0)?,
                    child_id: r.get(1)?,
                    lifecycle: r.get(2)?,
                    wait_reason: r.get(3)?,
                    initial_prompt: r.get(4)?,
                    access_mode: r.get(5)?,
                    parent_binding: r.get(6)?,
                })
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
        };
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            last_child_id = row.child_id.clone();
            if row
                .parent_binding
                .as_deref()
                .is_some_and(is_binding_missing)
            {
                tx.execute(
                    "UPDATE delegated_subthreads
                     SET lifecycle='orphaned', state_reason='bindingMissing', wait_reason=NULL,
                         offered_wake_id=NULL, initial_prompt=NULL, updated_at=?3
                     WHERE project_id=?1 AND child_chat_id=?2",
                    params![row.project_id, row.child_id, now],
                )
                .db()?;
                report.orphaned.push(row.child_id);
                continue;
            }
            if matches!(row.lifecycle.as_str(), "starting" | "running" | "waiting") {
                let latest_turn: Option<String> = tx
                    .query_row(
                        "SELECT state FROM turns
                         WHERE project_id=?1 AND chat_id=?2
                         ORDER BY created_at DESC, ordinal DESC LIMIT 1",
                        params![row.project_id, row.child_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .db()?;
                let is_live = latest_turn.as_deref().is_some_and(|state| {
                    !matches!(
                        state,
                        "completed" | "interrupted" | "cancelled" | "failed" | "deliveryUnknown"
                    )
                });
                if !is_live {
                    tx.execute(
                        "UPDATE delegated_subthreads
                         SET lifecycle='failed', state_reason='appClosed', wait_reason=NULL,
                             initial_prompt=NULL, settle_generation=settle_generation+1, updated_at=?3
                         WHERE project_id=?1 AND child_chat_id=?2",
                        params![row.project_id, row.child_id, now],
                    )
                    .db()?;
                    report.failed_app_closed.push(row.child_id);
                }
                continue;
            }
            if row.lifecycle == "queued" {
                let has_turn: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2)",
                        params![row.project_id, row.child_id],
                        |r| r.get(0),
                    )
                    .db()?;
                if has_turn {
                    continue;
                }
                if row.wait_reason.as_deref() == Some("spawnApproval") {
                    tx.execute(
                        "UPDATE delegated_subthreads
                         SET lifecycle='cancelled', state_reason='appClosed', wait_reason=NULL,
                             initial_prompt=NULL, updated_at=?3
                         WHERE project_id=?1 AND child_chat_id=?2",
                        params![row.project_id, row.child_id, now],
                    )
                    .db()?;
                    report.cancelled_unapproved.push(row.child_id);
                } else if let Some(prompt) = row.initial_prompt {
                    report.redispatch_queued.push(RedispatchChild {
                        project_id: row.project_id,
                        child_chat_id: row.child_id,
                        initial_prompt: prompt,
                        access_mode: row.access_mode,
                    });
                } else {
                    tx.execute(
                        "UPDATE delegated_subthreads
                         SET lifecycle='failed', state_reason='appClosed', wait_reason=NULL,
                             settle_generation=settle_generation+1, updated_at=?3
                         WHERE project_id=?1 AND child_chat_id=?2",
                        params![row.project_id, row.child_id, now],
                    )
                    .db()?;
                    report.failed_app_closed.push(row.child_id);
                }
            }
        }
    }
}

fn reconcile_missing_parent_bindings(
    tx: &Transaction<'_>,
    now: i64,
    is_binding_missing: &impl Fn(&str) -> bool,
    report: &mut ReconcileReport,
) -> AppResult<Vec<(String, String, String)>> {
    let mut orphaned_rows = Vec::new();
    let mut last_child_id = String::new();
    loop {
        let rows: Vec<(String, String, String, Option<String>)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT d.project_id, d.parent_chat_id, d.child_chat_id, p_sess.binding_id
                     FROM delegated_subthreads d
                     LEFT JOIN chat_session_heads p_head
                       ON p_head.project_id = d.project_id AND p_head.chat_id = d.parent_chat_id
                     LEFT JOIN agent_sessions p_sess ON p_sess.id = p_head.session_id
                     WHERE d.lifecycle <> 'orphaned' AND d.child_chat_id > ?1
                     ORDER BY d.child_chat_id ASC LIMIT ?2",
                )
                .db()?;
            stmt.query_map(params![last_child_id, RECONCILE_BATCH_SIZE], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
        };
        if rows.is_empty() {
            return Ok(orphaned_rows);
        }
        for (project_id, parent_chat_id, child_id, parent_binding) in rows {
            last_child_id = child_id.clone();
            if parent_binding.as_deref().is_some_and(is_binding_missing) {
                tx.execute(
                    "UPDATE delegated_subthreads
                     SET lifecycle='orphaned', state_reason='bindingMissing', wait_reason=NULL,
                         offered_wake_id=NULL, initial_prompt=NULL, updated_at=?3
                     WHERE project_id=?1 AND child_chat_id=?2",
                    params![project_id, child_id, now],
                )
                .db()?;
                report.orphaned.push(child_id.clone());
                orphaned_rows.push((project_id, parent_chat_id, child_id));
            }
        }
    }
}

pub fn list_queued_redispatch(
    database: &Database,
    limit: usize,
) -> AppResult<Vec<RedispatchChild>> {
    let connection = database.connection();
    let mut stmt = connection
        .prepare(
            "SELECT d.project_id, d.child_chat_id, d.access_mode, d.initial_prompt
             FROM delegated_subthreads d
             WHERE d.lifecycle = 'queued'
               AND d.wait_reason IS NULL
               AND d.initial_prompt IS NOT NULL
               AND NOT EXISTS(
                 SELECT 1 FROM turns t
                 WHERE t.project_id = d.project_id AND t.chat_id = d.child_chat_id
               )
             ORDER BY d.created_at ASC LIMIT ?1",
        )
        .db()?;
    let rows = stmt
        .query_map([limit.min(128) as i64], |row| {
            Ok(RedispatchChild {
                project_id: row.get(0)?,
                child_chat_id: row.get(1)?,
                access_mode: row.get(2)?,
                initial_prompt: row.get(3)?,
            })
        })
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}
