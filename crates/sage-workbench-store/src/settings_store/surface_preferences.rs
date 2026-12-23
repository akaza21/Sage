use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfacePreferences {
    pub show_labels: bool,
    pub usage_rings: bool,
    pub recent_results: bool,
    pub since_you_left: bool,
    pub open_new_threads_in_agent: bool,
    pub request_notices: bool,
}

impl Default for SurfacePreferences {
    fn default() -> Self {
        Self {
            show_labels: false,
            usage_rings: true,
            recent_results: true,
            since_you_left: true,
            open_new_threads_in_agent: false,
            request_notices: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS surface_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_labels INTEGER NOT NULL CHECK (show_labels IN (0, 1)),
           usage_rings INTEGER NOT NULL CHECK (usage_rings IN (0, 1)),
           recent_results INTEGER NOT NULL CHECK (recent_results IN (0, 1)),
           since_you_left INTEGER NOT NULL CHECK (since_you_left IN (0, 1)),
           open_new_threads_in_agent INTEGER NOT NULL CHECK (open_new_threads_in_agent IN (0, 1)),
           request_notices INTEGER NOT NULL CHECK (request_notices IN (0, 1))
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn surface_preferences(&self) -> AppResult<SurfacePreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .query_row(
                "SELECT show_labels, usage_rings, recent_results, since_you_left,
                        open_new_threads_in_agent, request_notices
                 FROM surface_preferences WHERE singleton = 1",
                [],
                |row| {
                    Ok(SurfacePreferences {
                        show_labels: row.get(0)?,
                        usage_rings: row.get(1)?,
                        recent_results: row.get(2)?,
                        since_you_left: row.get(3)?,
                        open_new_threads_in_agent: row.get(4)?,
                        request_notices: row.get(5)?,
                    })
                },
            )
            .optional()
            .db()?
            .unwrap_or_default())
    }

    pub fn set_surface_preferences(&self, value: SurfacePreferences) -> AppResult<()> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO surface_preferences(singleton, show_labels, usage_rings,
                   recent_results, since_you_left, open_new_threads_in_agent, request_notices)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(singleton) DO UPDATE SET
                   show_labels = excluded.show_labels, usage_rings = excluded.usage_rings,
                   recent_results = excluded.recent_results,
                   since_you_left = excluded.since_you_left,
                   open_new_threads_in_agent = excluded.open_new_threads_in_agent,
                   request_notices = excluded.request_notices",
                params![
                    value.show_labels,
                    value.usage_rings,
                    value.recent_results,
                    value.since_you_left,
                    value.open_new_threads_in_agent,
                    value.request_notices
                ],
            )
            .db()?;
        Ok(())
    }
}
