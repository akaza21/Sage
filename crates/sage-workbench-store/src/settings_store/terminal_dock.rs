use super::*;
use rusqlite::OptionalExtension;
use sage_db::error::SqliteResultExt;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS terminal_dock (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           visible INTEGER NOT NULL CHECK (visible IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn terminal_dock_visible(&self) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .query_row(
                "SELECT visible FROM terminal_dock WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .db()?
            .unwrap_or(false))
    }

    pub fn set_terminal_dock_visible(&self, visible: bool) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO terminal_dock(singleton, visible) VALUES (1, ?1)
             ON CONFLICT(singleton) DO UPDATE SET visible=excluded.visible",
                [visible],
            )
            .db()?;
        Ok(visible)
    }
}
