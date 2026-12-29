use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;

const MAX_SKIPPED_QUESTIONS: i64 = 512;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS skipped_questions (
           sequence INTEGER PRIMARY KEY,
           request_id TEXT NOT NULL UNIQUE
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn skipped_questions(&self) -> AppResult<Vec<String>> {
        self.lock()
            .values("SELECT request_id FROM skipped_questions", [])
    }

    pub fn skip_question(&self, request_id: &str) -> AppResult<()> {
        self.change(|transaction| {
            transaction.run(
                "INSERT OR IGNORE INTO skipped_questions(request_id) VALUES (?1)",
                [request_id],
            )?;
            transaction.run(
                "DELETE FROM skipped_questions WHERE sequence <=
                   (SELECT MAX(sequence) FROM skipped_questions) - ?1",
                params![MAX_SKIPPED_QUESTIONS],
            )?;
            Ok(())
        })
    }
}
