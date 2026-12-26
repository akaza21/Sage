use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "surface_preferences",
    columns: &[
        "show_labels",
        "usage_rings",
        "recent_results",
        "since_you_left",
        "open_new_threads_in_agent",
        "request_notices",
    ],
};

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
    connection.script(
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
}

impl SettingsStore {
    pub fn surface_preferences(&self) -> AppResult<SurfacePreferences> {
        let stored = ROW.read(&self.read_connection(), |row| {
            Ok(SurfacePreferences {
                show_labels: row.get(0)?,
                usage_rings: row.get(1)?,
                recent_results: row.get(2)?,
                since_you_left: row.get(3)?,
                open_new_threads_in_agent: row.get(4)?,
                request_notices: row.get(5)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_surface_preferences(&self, value: SurfacePreferences) -> AppResult<()> {
        ROW.save(
            &self.lock(),
            params![
                value.show_labels,
                value.usage_rings,
                value.recent_results,
                value.since_you_left,
                value.open_new_threads_in_agent,
                value.request_notices,
            ],
        )
    }
}
