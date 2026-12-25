use rusqlite::params;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt, query::Query};

use super::{SubthreadState, WaitReason};
use crate::named::Named;

#[derive(Debug, Clone, Copy)]
pub struct SubthreadTransition<'a> {
    from: &'a [SubthreadState],
    to: SubthreadState,
    reason: Option<&'a str>,
    waits_for: Option<WaitReason>,
    settles: bool,
}

impl<'a> SubthreadTransition<'a> {
    pub const fn new(from: &'a [SubthreadState], to: SubthreadState) -> Self {
        Self {
            from,
            to,
            reason: None,
            waits_for: None,
            settles: false,
        }
    }

    pub const fn because(mut self, reason: Option<&'a str>) -> Self {
        self.reason = reason;
        self
    }

    pub const fn waiting_for(mut self, reason: Option<WaitReason>) -> Self {
        self.waits_for = reason;
        self
    }

    pub const fn settling(mut self, settles: bool) -> Self {
        self.settles = settles;
        self
    }
}

pub fn move_subthread(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
    transition: SubthreadTransition<'_>,
) -> AppResult<Option<String>> {
    let SubthreadTransition {
        from,
        to,
        reason,
        waits_for,
        settles,
    } = transition;
    let from: Vec<_> = from
        .iter()
        .map(|state| format!("'{}'", state.as_str()))
        .collect();
    let mut moved = database.write_connection()?.rows(
        &format!(
            "UPDATE delegated_subthreads
             SET lifecycle=?3, state_reason=?4, wait_reason=?5,
                 settle_generation=settle_generation+?6,
                 initial_prompt=CASE WHEN ?3='queued' THEN initial_prompt END,
                 last_progress_at=?7, updated_at=?7
             WHERE project_id=?1 AND child_chat_id=?2 AND lifecycle IN ({})
             RETURNING parent_chat_id",
            from.join(",")
        ),
        params![
            project_id,
            child_chat_id,
            to.as_str(),
            reason,
            Named(waits_for),
            settles,
            now_millis(),
        ],
        |row| row.get(0),
    )?;
    Ok(moved.pop())
}

pub fn flush_last_progress_at(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
    progress_at_ms: i64,
) -> AppResult<()> {
    database.write_connection()?.run(
        "UPDATE delegated_subthreads
             SET last_progress_at = MAX(COALESCE(last_progress_at, 0), ?3)
             WHERE project_id=?1 AND child_chat_id=?2",
        params![project_id, child_chat_id, progress_at_ms],
    )?;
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
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let state = tx.maybe(
        "SELECT lifecycle FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2 AND child_chat_id=?3",
        params![project_id, parent_chat_id, child_chat_id],
        |row| row.get::<_, Named<SubthreadState>>(0),
    )?;
    let Some(Named(state)) = state else {
        return Ok(None);
    };
    let mut cancelled_ids: Vec<String> = tx.rows(
        "UPDATE delegated_subthreads
             SET lifecycle='cancelled', state_reason=?3, wait_reason=NULL, initial_prompt=NULL,
                 settle_generation=settle_generation+?4, updated_at=?5
             WHERE project_id=?1 AND (child_chat_id=?2 OR (?6 AND parent_chat_id=?2))
               AND lifecycle IN ('queued','starting','running','waiting') AND NOT ?7
             RETURNING child_chat_id",
        params![
            project_id,
            child_chat_id,
            reason,
            notify_parent,
            now_millis(),
            cascade,
            state.is_settled(),
        ],
        |row| row.get(0),
    )?;
    tx.commit().db()?;
    cancelled_ids.sort_by_key(|id| id != child_chat_id);
    Ok(Some(CancelSubthreadOutcome {
        already_settled: state.is_settled(),
        cancelled_ids,
    }))
}

pub fn cancel_descendants_in_store(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    reason: &str,
) -> AppResult<Vec<String>> {
    settle_descendants(
        database,
        [project_id, parent_chat_id, reason],
        "lifecycle='cancelled'",
        "lifecycle IN ('queued','starting','running','waiting')",
    )
}

pub fn mark_descendants_orphaned(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    reason: &str,
) -> AppResult<Vec<String>> {
    settle_descendants(
        database,
        [project_id, parent_chat_id, reason],
        "lifecycle='orphaned', offered_wake_id=NULL",
        "lifecycle <> 'orphaned'",
    )
}

fn settle_descendants(
    database: &Database,
    [project_id, parent_chat_id, reason]: [&str; 3],
    settled: &str,
    unsettled: &str,
) -> AppResult<Vec<String>> {
    let connection = database.write_connection()?;
    connection.rows(
        &format!(
            "UPDATE delegated_subthreads
             SET {settled}, state_reason=?3, wait_reason=NULL, initial_prompt=NULL, updated_at=?4
             WHERE project_id=?1 AND {unsettled} AND child_chat_id IN (
               SELECT child_chat_id FROM delegated_subthreads
               WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2) AND {unsettled}
               LIMIT 64)
             RETURNING child_chat_id"
        ),
        params![project_id, parent_chat_id, reason, now_millis()],
        |row| row.get(0),
    )
}
