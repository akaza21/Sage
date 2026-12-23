use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::{SettingsStore, table_has_column};

const MAX_SAVED_VIEWS: i64 = 50;
const MAX_NAME_CHARS: usize = 80;
const MAX_QUERY_CHARS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedThreadView {
    pub name: String,
    pub status: String,
    pub project: Option<String>,
    pub query: String,
    pub layout: String,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS saved_thread_views (
           name TEXT PRIMARY KEY,
           status TEXT NOT NULL,
           project TEXT,
           query TEXT NOT NULL,
           layout TEXT NOT NULL DEFAULT 'List'
         ) STRICT;",
        )
        .db()?;
    if !table_has_column(connection, "saved_thread_views", "layout")? {
        connection
            .execute_batch(
                "ALTER TABLE saved_thread_views ADD COLUMN layout TEXT NOT NULL DEFAULT 'List';",
            )
            .db()?;
    }
    Ok(())
}

impl SettingsStore {
    pub fn saved_thread_views(&self) -> AppResult<Vec<SavedThreadView>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare(
                "SELECT name, status, project, query, layout FROM saved_thread_views
                 ORDER BY rowid LIMIT ?1",
            )
            .db()?;
        let views = statement
            .query_map([MAX_SAVED_VIEWS], |row| {
                Ok(SavedThreadView {
                    name: row.get(0)?,
                    status: row.get(1)?,
                    project: row.get(2)?,
                    query: row.get(3)?,
                    layout: row.get(4)?,
                })
            })
            .db()?;
        views.collect::<Result<_, _>>().db()
    }

    pub fn save_thread_view(&self, view: &SavedThreadView) -> AppResult<()> {
        let name = view.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(AppError::InvalidRequest(format!(
                "A view needs a name of at most {MAX_NAME_CHARS} characters."
            )));
        }
        if view.query.chars().count() > MAX_QUERY_CHARS {
            return Err(AppError::InvalidRequest(
                "The search text is too long to save.".into(),
            ));
        }
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = connection
            .execute(
                "INSERT INTO saved_thread_views(name, status, project, query, layout)
                 SELECT ?1, ?2, ?3, ?4, ?6
                 WHERE (SELECT COUNT(*) FROM saved_thread_views WHERE name <> ?1) < ?5
                 ON CONFLICT(name) DO UPDATE SET
                   status = excluded.status, project = excluded.project, query = excluded.query,
                   layout = excluded.layout",
                params![
                    name,
                    view.status,
                    view.project,
                    view.query,
                    MAX_SAVED_VIEWS,
                    view.layout
                ],
            )
            .db()?;
        if saved == 0 {
            return Err(AppError::InvalidRequest(format!(
                "There are already {MAX_SAVED_VIEWS} saved views. Delete one first."
            )));
        }
        Ok(())
    }

    pub fn delete_saved_thread_view(&self, name: &str) -> AppResult<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execute("DELETE FROM saved_thread_views WHERE name = ?1", [name])
            .db()?;
        Ok(())
    }
}
