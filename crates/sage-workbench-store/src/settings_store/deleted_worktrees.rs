//! Projects whose folder was a worktree that Sage deleted.

use std::collections::HashSet;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;

const MAX_REMEMBERED: i64 = 4 * sage_project::MAX_PROJECTS;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS deleted_worktrees (
           sequence INTEGER PRIMARY KEY,
           project_id TEXT NOT NULL UNIQUE
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn deleted_worktrees(&self) -> AppResult<HashSet<String>> {
        let ids = self
            .read_connection()
            .values("SELECT project_id FROM deleted_worktrees", [])?;
        Ok(HashSet::from_iter(ids))
    }

    pub fn remember_deleted_worktree(&self, project_id: &str) -> AppResult<()> {
        self.change(|transaction| {
            transaction.run(
                "INSERT OR REPLACE INTO deleted_worktrees(project_id) VALUES (?1)",
                [project_id],
            )?;
            transaction.run(
                "DELETE FROM deleted_worktrees WHERE sequence <= (
                   SELECT MAX(sequence) FROM deleted_worktrees) - ?1",
                [MAX_REMEMBERED],
            )?;
            Ok(())
        })
    }

    pub fn forget_deleted_worktree(&self, project_id: &str) -> AppResult<()> {
        self.lock().run(
            "DELETE FROM deleted_worktrees WHERE project_id=?1",
            [project_id],
        )?;
        Ok(())
    }
}
