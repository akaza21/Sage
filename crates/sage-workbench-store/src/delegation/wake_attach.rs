use rusqlite::params;
use sage_core::{error::AppResult, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};

use super::wakes::{ChildGenerationRef, PendingWakeChild, collect_pending_wake_children};

pub fn peek_pending_attached_updates(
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
    collect_pending_wake_children(database, project_id, parent_chat_id, 8)
}

pub fn commit_attached_updates(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    children: &[ChildGenerationRef],
) -> AppResult<()> {
    if children.is_empty() {
        return Ok(());
    }
    let now = now_millis();
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    for item in children {
        tx.execute(
            "UPDATE delegated_subthreads
             SET notified_generation = MIN(settle_generation, MAX(notified_generation, ?3)),
                 updated_at = ?4
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, item.child_chat_id, item.generation, now],
        )
        .db()?;
    }
    let has_more_pending: bool = tx
        .query_row(
            "SELECT EXISTS(
               SELECT 1 FROM delegated_subthreads
               WHERE project_id=?1 AND parent_chat_id=?2
                 AND wake_mode='always'
                 AND lifecycle <> 'orphaned'
                 AND notified_generation < settle_generation
                 AND offered_wake_id IS NULL
             )",
            params![project_id, parent_chat_id],
            |r| r.get(0),
        )
        .db()?;
    if !has_more_pending {
        tx.execute(
            "UPDATE delegation_wakes
             SET state='accepted', updated_at=?3
             WHERE project_id=?1 AND parent_chat_id=?2
               AND mode='capped' AND state='offered'",
            params![project_id, parent_chat_id, now],
        )
        .db()?;
    }
    tx.commit().db()?;
    Ok(())
}
