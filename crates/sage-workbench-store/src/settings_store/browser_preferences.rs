use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::columns::add_column;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "browser_preferences",
    columns: &[
        "show_full_url",
        "search_engine",
        "download_dir",
        "ask_download",
    ],
};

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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserPreferences {
    pub show_full_url: bool,
    #[serde(default)]
    pub search_engine: SearchEngine,
    #[serde(default)]
    pub download_dir: Option<String>,
    #[serde(default)]
    pub ask_download: bool,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS browser_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           show_full_url INTEGER NOT NULL CHECK (show_full_url IN (0, 1)),
           search_engine TEXT NOT NULL DEFAULT 'google',
           download_dir TEXT,
           ask_download INTEGER NOT NULL DEFAULT 0 CHECK (ask_download IN (0, 1))
         ) STRICT;",
    )?;
    for (column, definition) in [
        ("search_engine", "TEXT NOT NULL DEFAULT 'google'"),
        ("download_dir", "TEXT"),
        (
            "ask_download",
            "INTEGER NOT NULL DEFAULT 0 CHECK (ask_download IN (0, 1))",
        ),
    ] {
        add_column(connection, ROW.table, column, definition)?;
    }
    Ok(())
}

fn named_folder(folder: Option<String>) -> Option<String> {
    folder
        .map(|folder| folder.trim().to_owned())
        .filter(|folder| !folder.is_empty())
}

impl SettingsStore {
    pub fn browser_preferences(&self) -> AppResult<BrowserPreferences> {
        let stored = ROW.read(&self.read_connection(), |row| {
            Ok(BrowserPreferences {
                show_full_url: row.get(0)?,
                search_engine: SearchEngine::parse(&row.get::<_, String>(1)?),
                download_dir: named_folder(row.get(2)?),
                ask_download: row.get(3)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_browser_preferences(
        &self,
        mut value: BrowserPreferences,
    ) -> AppResult<BrowserPreferences> {
        value.download_dir = named_folder(value.download_dir);
        ROW.save(
            &self.lock(),
            params![
                value.show_full_url,
                value.search_engine.as_str(),
                value.download_dir,
                value.ask_download,
            ],
        )?;
        Ok(value)
    }
}
