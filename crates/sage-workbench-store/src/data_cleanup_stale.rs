use sage_core::error::{AppError, AppResult};
use sage_db::{database::Database, query::Query};

use crate::data_cleanup::{CleanupScope, scope_condition};

const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;

pub(crate) const MAX_STALE_PROJECTS: i64 = 1024;

pub fn stale_scope(cutoff: i64, now: i64) -> AppResult<CleanupScope> {
    if cutoff <= 0 || cutoff > now.saturating_sub(DAY_MILLIS) {
        return Err(AppError::InvalidRequest(
            "Choose a cutoff at least a day ago".into(),
        ));
    }
    Ok(CleanupScope::Stale(cutoff))
}

pub trait StaleChatStore {
    fn stale_chat_count(&self, scope: CleanupScope) -> AppResult<u64>;

    fn stale_projects(&self, scope: CleanupScope) -> AppResult<Vec<String>>;
}

impl StaleChatStore for Database {
    fn stale_chat_count(&self, scope: CleanupScope) -> AppResult<u64> {
        let condition = scope_condition(scope);
        self.connection()
            .one(
                &format!("SELECT COUNT(*) FROM chats c WHERE {condition}"),
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count.max(0) as u64)
    }

    fn stale_projects(&self, scope: CleanupScope) -> AppResult<Vec<String>> {
        let condition = scope_condition(scope);
        let connection = self.connection();
        connection.rows(
            &format!(
                "SELECT DISTINCT c.project_id FROM chats c WHERE {condition}
                 ORDER BY c.project_id LIMIT ?1"
            ),
            [MAX_STALE_PROJECTS],
            |row| row.get(0),
        )
    }
}
