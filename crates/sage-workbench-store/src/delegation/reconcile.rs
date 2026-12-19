use rusqlite::{OptionalExtension, params};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};

use super::wakes::ChildGenerationRef;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub failed_app_closed: Vec<String>,
    pub cancelled_unapproved: Vec<String>,
    pub redispatch_queued: Vec<(String, String)>,
    pub orphaned: Vec<String>,
    pub accepted_from_turn_h1: Vec<String>,
    pub reset_offered_wakes: Vec<String>,
}

struct ReconcileRow {
    project_id: String,
    child_id: String,
    lifecycle: String,
    wait_reason: Option<String>,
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

    // 1. Hardening H1 + Case 5: reconcile offered wakes before anything else.
    let offered: Vec<(String, String, String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT wake_id, project_id, parent_chat_id, child_generations_json
                 FROM delegation_wakes
                 WHERE state='offered' AND mode <> 'capped'
                 LIMIT 128",
            )
            .db()?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
    };

    for (wake_id, project_id, parent_chat_id, json) in offered {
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

    // 2. Case 3: parent binding missing -> orphaned.
    let all_rows: Vec<ReconcileRow> = {
        let mut stmt = tx
            .prepare(
                "SELECT d.project_id, d.child_chat_id, d.lifecycle, d.wait_reason,
                        p_sess.binding_id
                 FROM delegated_subthreads d
                 LEFT JOIN chat_session_heads p_head
                   ON p_head.project_id = d.project_id AND p_head.chat_id = d.parent_chat_id
                 LEFT JOIN agent_sessions p_sess ON p_sess.id = p_head.session_id
                 WHERE d.lifecycle <> 'orphaned'
                 LIMIT 256",
            )
            .db()?;
        stmt.query_map([], |r| {
            Ok(ReconcileRow {
                project_id: r.get(0)?,
                child_id: r.get(1)?,
                lifecycle: r.get(2)?,
                wait_reason: r.get(3)?,
                parent_binding: r.get(4)?,
            })
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?
    };

    for ReconcileRow {
        project_id,
        child_id,
        lifecycle,
        wait_reason,
        parent_binding,
    } in all_rows
    {
        if parent_binding.as_deref().is_some_and(&is_binding_missing) {
            tx.execute(
                "UPDATE delegated_subthreads
                 SET lifecycle='orphaned', state_reason='bindingMissing', wait_reason=NULL,
                     offered_wake_id=NULL, updated_at=?3
                 WHERE project_id=?1 AND child_chat_id=?2",
                params![project_id, child_id, now],
            )
            .db()?;
            report.orphaned.push(child_id);
            continue;
        }

        // Case 1: starting/running/waiting whose latest turn is terminal (or missing after restart).
        if matches!(lifecycle.as_str(), "starting" | "running" | "waiting") {
            let latest_turn: Option<String> = tx
                .query_row(
                    "SELECT state FROM turns
                     WHERE project_id=?1 AND chat_id=?2
                     ORDER BY created_at DESC, ordinal DESC LIMIT 1",
                    params![project_id, child_id],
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
                         settle_generation=settle_generation+1, updated_at=?3
                     WHERE project_id=?1 AND child_chat_id=?2",
                    params![project_id, child_id, now],
                )
                .db()?;
                report.failed_app_closed.push(child_id);
            }
            continue;
        }

        // Case 2: queued with no turn.
        if lifecycle == "queued" {
            let has_turn: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2)",
                    params![project_id, child_id],
                    |r| r.get(0),
                )
                .db()?;
            if !has_turn {
                if wait_reason.as_deref() == Some("spawnApproval") {
                    tx.execute(
                        "UPDATE delegated_subthreads
                         SET lifecycle='cancelled', state_reason='appClosed', wait_reason=NULL,
                             updated_at=?3
                         WHERE project_id=?1 AND child_chat_id=?2",
                        params![project_id, child_id, now],
                    )
                    .db()?;
                    report.cancelled_unapproved.push(child_id);
                } else {
                    report.redispatch_queued.push((project_id, child_id));
                }
            }
        }
    }

    tx.commit().db()?;
    Ok(report)
}
