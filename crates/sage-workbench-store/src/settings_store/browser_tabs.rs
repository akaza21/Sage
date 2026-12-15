use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_PERSISTED_BROWSER_TABS: usize = 512;
const MAX_PERSISTED_HISTORY_ENTRIES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedBrowserTab {
    pub id: u64,
    pub project_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub history: Vec<String>,
    pub history_cursor: Option<usize>,
    pub position: usize,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_tabs (
           id INTEGER PRIMARY KEY CHECK (id >= 1),
           project_id TEXT NOT NULL DEFAULT '',
           url TEXT,
           title TEXT,
           history_json TEXT NOT NULL DEFAULT '[]',
           history_cursor INTEGER,
           position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_browser_tabs_project_pos
           ON browser_tabs(project_id, position, id);",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn load_browser_tabs(&self) -> AppResult<Vec<PersistedBrowserTab>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = connection
            .prepare(
                "SELECT id, project_id, url, title, history_json, history_cursor, position
                 FROM browser_tabs
                 ORDER BY project_id ASC, position ASC, id ASC
                 LIMIT ?1",
            )
            .db()?;
        let rows = stmt
            .query_map(params![MAX_PERSISTED_BROWSER_TABS as i64], |row| {
                let id_raw: i64 = row.get(0)?;
                let project_raw: String = row.get(1)?;
                let url: Option<String> = row.get(2)?;
                let title: Option<String> = row.get(3)?;
                let history_json: String = row.get(4)?;
                let cursor_raw: Option<i64> = row.get(5)?;
                let pos_raw: i64 = row.get(6)?;
                let mut history: Vec<String> =
                    serde_json::from_str(&history_json).unwrap_or_default();
                if history.len() > MAX_PERSISTED_HISTORY_ENTRIES {
                    let drop_n = history.len() - MAX_PERSISTED_HISTORY_ENTRIES;
                    history.drain(0..drop_n);
                }
                let history_cursor = cursor_raw
                    .and_then(|c| usize::try_from(c).ok())
                    .filter(|c| *c < history.len());
                Ok(PersistedBrowserTab {
                    id: u64::try_from(id_raw).unwrap_or(1).max(1),
                    project_id: (!project_raw.is_empty()).then_some(project_raw),
                    url,
                    title,
                    history,
                    history_cursor,
                    position: usize::try_from(pos_raw).unwrap_or(0),
                })
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.db()?);
        }
        Ok(out)
    }

    pub fn save_browser_tabs(&self, tabs: &[PersistedBrowserTab]) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = connection.transaction().db()?;
        tx.execute("DELETE FROM browser_tabs", []).db()?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO browser_tabs
                     (id, project_id, url, title, history_json, history_cursor, position)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .db()?;
            for (fallback_pos, tab) in tabs.iter().take(MAX_PERSISTED_BROWSER_TABS).enumerate() {
                let mut hist = tab.history.clone();
                if hist.len() > MAX_PERSISTED_HISTORY_ENTRIES {
                    let drop_n = hist.len() - MAX_PERSISTED_HISTORY_ENTRIES;
                    hist.drain(0..drop_n);
                }
                let cursor = tab
                    .history_cursor
                    .filter(|c| *c < hist.len())
                    .map(|c| c as i64);
                let history_json = serde_json::to_string(&hist).unwrap_or_else(|_| "[]".to_owned());
                let project_id = tab.project_id.as_deref().unwrap_or("");
                let position = i64::try_from(tab.position).unwrap_or(fallback_pos as i64);
                stmt.execute(params![
                    tab.id.max(1) as i64,
                    project_id,
                    tab.url.as_deref(),
                    tab.title.as_deref(),
                    history_json,
                    cursor,
                    position,
                ])
                .db()?;
            }
        }
        tx.commit().db()?;
        Ok(())
    }
}
