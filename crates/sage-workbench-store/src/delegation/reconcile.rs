use rusqlite::{Transaction, params};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt, query::Query};

use super::wakes::{accept_wake, lose_wake, read_generations};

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
    pub accepted_from_turn_h1: Vec<String>,
}

type ActiveChild = (
    String,
    String,
    bool,
    Option<bool>,
    Option<String>,
    String,
    Option<bool>,
);

pub fn reconcile_delegation_on_startup(
    database: &Database,
    is_binding_missing: impl Fn(&str) -> bool,
) -> AppResult<ReconcileReport> {
    let mut report = ReconcileReport::default();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    settle_offered_wakes(&tx, &mut report)?;
    orphan_children_of_missing_bindings(&tx, is_binding_missing)?;
    settle_active_children(&tx, &mut report)?;
    tx.commit().db()?;
    Ok(report)
}

pub fn reconcile_missing_delegation_parent_bindings(
    database: &Database,
    is_binding_missing: impl Fn(&str) -> bool,
) -> AppResult<Vec<(String, String, String)>> {
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let orphaned = orphan_children_of_missing_bindings(&tx, is_binding_missing)?;
    tx.commit().db()?;
    Ok(orphaned)
}

fn settle_offered_wakes(tx: &Transaction<'_>, report: &mut ReconcileReport) -> AppResult<()> {
    let offered: Vec<(String, String, String, bool)> = tx.rows(
        "SELECT wake_id, project_id, child_generations_json, EXISTS(
           SELECT 1 FROM turns t
           WHERE t.project_id=w.project_id AND t.chat_id=w.parent_chat_id
             AND t.client_intent_id=w.wake_id AND t.state NOT IN ('failed','deliveryUnknown'))
         FROM delegation_wakes w WHERE state='offered' AND mode <> 'capped'",
        [],
        |row| row.try_into(),
    )?;
    for (wake_id, project_id, children, started_a_turn) in offered {
        let children = read_generations(&children);
        let mut was_read = !children.is_empty();
        for child in &children {
            was_read = was_read
                && tx.one(
                    "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
                     WHERE project_id=?1 AND child_chat_id=?2 AND acked_generation >= ?3)",
                    params![project_id, child.child_chat_id, child.generation],
                    |row| row.get(0),
                )?;
        }
        if started_a_turn || was_read {
            accept_wake(tx, &wake_id, None)?;
            report.accepted_from_turn_h1.push(wake_id);
        } else {
            lose_wake(tx, &wake_id)?;
        }
    }
    Ok(())
}

fn settle_active_children(tx: &Transaction<'_>, report: &mut ReconcileReport) -> AppResult<()> {
    let active: Vec<ActiveChild> = tx.rows(
        "SELECT project_id, child_chat_id, lifecycle='queued', wait_reason='spawnApproval',
                initial_prompt, access_mode,
                (SELECT state NOT IN
                   ('completed','interrupted','cancelled','failed','deliveryUnknown')
                 FROM turns t WHERE t.project_id=d.project_id AND t.chat_id=d.child_chat_id
                 ORDER BY t.created_at DESC, t.ordinal DESC LIMIT 1)
         FROM delegated_subthreads d
         WHERE lifecycle IN ('queued','starting','running','waiting') ORDER BY child_chat_id",
        [],
        |row| row.try_into(),
    )?;
    for (project_id, child_id, queued, unapproved, prompt, access_mode, live_turn) in active {
        if live_turn == Some(true) || (queued && live_turn.is_some()) {
            continue;
        }
        let unapproved = queued && unapproved == Some(true);
        if let Some(initial_prompt) = prompt.filter(|_| queued && !unapproved) {
            report.redispatch_queued.push(RedispatchChild {
                project_id,
                child_chat_id: child_id,
                initial_prompt,
                access_mode,
            });
            continue;
        }
        tx.run(
            "UPDATE delegated_subthreads
             SET lifecycle=?3, state_reason='appClosed', wait_reason=NULL, initial_prompt=NULL,
                 settle_generation=settle_generation+?4, updated_at=?5
             WHERE project_id=?1 AND child_chat_id=?2",
            params![
                project_id,
                child_id,
                if unapproved { "cancelled" } else { "failed" },
                !unapproved,
                now_millis()
            ],
        )?;
        if unapproved {
            report.cancelled_unapproved.push(child_id);
        } else {
            report.failed_app_closed.push(child_id);
        }
    }
    Ok(())
}

fn orphan_children_of_missing_bindings(
    tx: &Transaction<'_>,
    is_binding_missing: impl Fn(&str) -> bool,
) -> AppResult<Vec<(String, String, String)>> {
    let parent_bindings: Vec<String> = tx.rows(
        "SELECT DISTINCT s.binding_id FROM delegated_subthreads d
         JOIN chat_session_heads h
           ON h.project_id = d.project_id AND h.chat_id = d.parent_chat_id
         JOIN agent_sessions s ON s.id = h.session_id
         WHERE d.lifecycle <> 'orphaned'",
        [],
        |row| row.get(0),
    )?;
    let mut orphaned = Vec::new();
    for binding in parent_bindings.iter().filter(|id| is_binding_missing(id)) {
        orphaned.extend(tx.rows(
            "UPDATE delegated_subthreads
             SET lifecycle='orphaned', state_reason='bindingMissing', wait_reason=NULL,
                 offered_wake_id=NULL, initial_prompt=NULL, updated_at=?2
             WHERE lifecycle <> 'orphaned' AND (project_id, parent_chat_id) IN (
               SELECT h.project_id, h.chat_id FROM chat_session_heads h
               JOIN agent_sessions s ON s.id = h.session_id WHERE s.binding_id=?1)
             RETURNING project_id, parent_chat_id, child_chat_id",
            params![binding, now_millis()],
            |row| <(String, String, String)>::try_from(row),
        )?);
    }
    Ok(orphaned)
}

pub fn list_queued_redispatch(
    database: &Database,
    limit: usize,
) -> AppResult<Vec<RedispatchChild>> {
    database.connection().rows(
        "SELECT project_id, child_chat_id, access_mode, initial_prompt
         FROM delegated_subthreads d
         WHERE lifecycle='queued' AND wait_reason IS NULL AND initial_prompt IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM turns t
             WHERE t.project_id = d.project_id AND t.chat_id = d.child_chat_id)
         ORDER BY created_at ASC LIMIT ?1",
        [limit.min(128) as i64],
        |row| {
            Ok(RedispatchChild {
                project_id: row.get(0)?,
                child_chat_id: row.get(1)?,
                access_mode: row.get(2)?,
                initial_prompt: row.get(3)?,
            })
        },
    )
}
