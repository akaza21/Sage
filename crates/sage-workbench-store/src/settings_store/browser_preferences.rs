use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserPreferences {
    pub show_full_url: bool,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_full_url INTEGER NOT NULL CHECK (show_full_url IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn browser_preferences(&self) -> AppResult<BrowserPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let show_full_url = connection
            .query_row(
                "SELECT show_full_url FROM browser_preferences WHERE singleton = 1",
                [],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .db()?;
        Ok(show_full_url
            .map(|show_full_url| BrowserPreferences { show_full_url })
            .unwrap_or_default())
    }

    pub fn set_browser_preferences(
        &self,
        value: BrowserPreferences,
    ) -> AppResult<BrowserPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO browser_preferences(singleton, show_full_url) VALUES (1, ?1)
             ON CONFLICT(singleton) DO UPDATE SET show_full_url = excluded.show_full_url",
                params![value.show_full_url],
            )
            .db()?;
        Ok(value)
    }
}
