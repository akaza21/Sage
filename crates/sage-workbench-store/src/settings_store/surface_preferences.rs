use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfacePreferences {
    pub show_labels: bool,
    pub usage_rings: bool,
}

impl Default for SurfacePreferences {
    fn default() -> Self {
        Self {
            show_labels: false,
            usage_rings: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS surface_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_labels INTEGER NOT NULL CHECK (show_labels IN (0, 1)),
           usage_rings INTEGER NOT NULL CHECK (usage_rings IN (0, 1))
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
                "SELECT show_labels, usage_rings FROM surface_preferences WHERE singleton = 1",
                [],
                |row| {
                    Ok(SurfacePreferences {
                        show_labels: row.get(0)?,
                        usage_rings: row.get(1)?,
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
                "INSERT INTO surface_preferences(singleton, show_labels, usage_rings)
                 VALUES (1, ?1, ?2)
                 ON CONFLICT(singleton) DO UPDATE SET
                   show_labels = excluded.show_labels, usage_rings = excluded.usage_rings",
                params![value.show_labels, value.usage_rings],
            )
            .db()?;
        Ok(())
    }
}
