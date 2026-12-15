use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

/// Default search engine for non-URL omnibox queries (`BP-2`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchEngine {
    #[default]
    Google,
    DuckDuckGo,
    Bing,
}

impl SearchEngine {
    pub const ALL: [Self; 3] = [Self::Google, Self::DuckDuckGo, Self::Bing];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::DuckDuckGo => "duckduckgo",
            Self::Bing => "bing",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Bing => "Bing",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "duckduckgo" | "ddg" => Self::DuckDuckGo,
            "bing" => Self::Bing,
            _ => Self::Google,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserPreferences {
    pub show_full_url: bool,
    #[serde(default)]
    pub search_engine: SearchEngine,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_full_url INTEGER NOT NULL CHECK (show_full_url IN (0, 1)),
           search_engine TEXT NOT NULL DEFAULT 'google'
         ) STRICT;",
        )
        .db()?;
    let mut stmt = connection
        .prepare("PRAGMA table_info(browser_preferences)")
        .db()?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if !cols.iter().any(|c| c == "search_engine") {
        connection
            .execute(
                "ALTER TABLE browser_preferences ADD COLUMN search_engine TEXT NOT NULL DEFAULT 'google'",
                [],
            )
            .db()?;
    }
    Ok(())
}

impl SettingsStore {
    pub fn browser_preferences(&self) -> AppResult<BrowserPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT show_full_url, search_engine FROM browser_preferences WHERE singleton = 1",
                [],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .db()?;
        Ok(row
            .map(|(show_full_url, engine)| BrowserPreferences {
                show_full_url,
                search_engine: SearchEngine::parse(&engine),
            })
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
                "INSERT INTO browser_preferences(singleton, show_full_url, search_engine) VALUES (1, ?1, ?2)
             ON CONFLICT(singleton) DO UPDATE SET show_full_url = excluded.show_full_url, search_engine = excluded.search_engine",
                params![value.show_full_url, value.search_engine.as_str()],
            )
            .db()?;
        Ok(value)
    }
}
