use sage_core::error::{AppResult, refuse};
use sage_db::{database::Database, query::Query};

use crate::data_cleanup::{CleanupScope, scope_condition};

const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;

pub(crate) const MAX_STALE_PROJECTS: i64 = 1024;

pub fn stale_scope(cutoff: i64, now: i64) -> AppResult<CleanupScope> {
    if cutoff <= 0 || cutoff > now.saturating_sub(DAY_MILLIS) {
        return refuse("Choose a cutoff at least a day ago");
    }
    Ok(CleanupScope::Stale(cutoff))
}

pub fn stale_chat_count(database: &Database, scope: CleanupScope) -> AppResult<u64> {
    let condition = scope_condition(scope);
    database
        .read_connection()
        .value::<i64>(
            &format!("SELECT COUNT(*) FROM chats c WHERE {condition}"),
            [],
        )
        .map(|count| count.max(0) as u64)
}

pub fn stale_projects(database: &Database, scope: CleanupScope) -> AppResult<Vec<String>> {
    let condition = scope_condition(scope);
    let connection = database.read_connection();
    connection.values(
        &format!(
            "SELECT DISTINCT c.project_id FROM chats c WHERE {condition}
             ORDER BY c.project_id LIMIT ?1"
        ),
        [MAX_STALE_PROJECTS],
    )
}
