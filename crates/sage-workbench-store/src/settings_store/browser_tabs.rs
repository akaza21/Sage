use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_PERSISTED_BROWSER_TABS: usize = 512;
const MAX_PERSISTED_URL_BYTES: usize = 8192;
const MAX_PERSISTED_TITLE_BYTES: usize = 512;
const MAX_PERSISTED_PINNED_ID_BYTES: usize = 128;

fn cap_utf8_bytes(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedBrowserTab {
    pub id: u64,
    pub project_id: Option<String>,
    #[serde(default)]
    pub chat_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub position: usize,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub pinned_app_id: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_tabs (
           id INTEGER PRIMARY KEY CHECK (id >= 1),
           project_id TEXT NOT NULL DEFAULT '',
           url TEXT,
           title TEXT,
           position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
           is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
           pinned_app_id TEXT,
           chat_id TEXT
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_browser_tabs_project_pos
           ON browser_tabs(project_id, position, id);",
        )
        .db()?;
    let mut stmt = connection.prepare("PRAGMA table_info(browser_tabs)").db()?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if !cols.iter().any(|c| c == "is_active") {
        connection
            .execute(
                "ALTER TABLE browser_tabs ADD COLUMN is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1))",
                [],
            )
            .db()?;
    }
    for column in ["pinned_app_id", "chat_id"] {
        if !cols.iter().any(|c| c == column) {
            connection
                .execute(
                    &format!("ALTER TABLE browser_tabs ADD COLUMN {column} TEXT"),
                    [],
                )
                .db()?;
        }
    }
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
                "SELECT id, project_id, url, title, position, is_active, pinned_app_id, chat_id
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
                let pos_raw: i64 = row.get(4)?;
                let active_raw: i64 = row.get(5)?;
                let pinned_app_id: Option<String> = row.get(6)?;
                Ok(PersistedBrowserTab {
                    id: u64::try_from(id_raw).unwrap_or(1).max(1),
                    project_id: (!project_raw.is_empty()).then_some(project_raw),
                    chat_id: row.get(7)?,
                    url: url.map(|u| cap_utf8_bytes(&u, MAX_PERSISTED_URL_BYTES)),
                    title: title.map(|t| cap_utf8_bytes(&t, MAX_PERSISTED_TITLE_BYTES)),
                    position: usize::try_from(pos_raw).unwrap_or(0),
                    is_active: active_raw != 0,
                    pinned_app_id: pinned_app_id
                        .map(|p| cap_utf8_bytes(&p, MAX_PERSISTED_PINNED_ID_BYTES))
                        .filter(|p| !p.is_empty()),
                })
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.db()?);
        }
        Ok(out)
    }

    /// Upserts a single browser tab row (`W9`/`Y4`). Never overwrites `is_active` on update —
    /// `set_active_browser_tab` is the sole atomic writer of the active marker.
    /// Returns `false` if the global 512-tab persisted cap prevented inserting a new tab.
    pub fn upsert_browser_tab(&self, tab: &PersistedBrowserTab) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = tab.id.max(1) as i64;
        let project_id = tab.project_id.as_deref().unwrap_or("");
        let url = tab
            .url
            .as_deref()
            .map(|u| cap_utf8_bytes(u, MAX_PERSISTED_URL_BYTES));
        let title = tab
            .title
            .as_deref()
            .map(|t| cap_utf8_bytes(t, MAX_PERSISTED_TITLE_BYTES));
        let pinned_app_id = tab
            .pinned_app_id
            .as_deref()
            .filter(|p| !p.is_empty())
            .map(|p| cap_utf8_bytes(p, MAX_PERSISTED_PINNED_ID_BYTES));
        let position = i64::try_from(tab.position).unwrap_or(0);
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM browser_tabs WHERE id = ?1)",
                params![id],
                |r| r.get(0),
            )
            .db()?;
        if !exists {
            let total: i64 = connection
                .query_row("SELECT COUNT(*) FROM browser_tabs", [], |r| r.get(0))
                .db()?;
            if total >= MAX_PERSISTED_BROWSER_TABS as i64 {
                return Ok(false);
            }
        }
        connection
            .execute(
                "INSERT INTO browser_tabs
                 (id, project_id, url, title, position, is_active, pinned_app_id, chat_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                   project_id = excluded.project_id,
                   url = excluded.url,
                   title = excluded.title,
                   position = excluded.position,
                   pinned_app_id = excluded.pinned_app_id,
                   chat_id = excluded.chat_id",
                params![
                    id,
                    project_id,
                    url.as_deref(),
                    title.as_deref(),
                    position,
                    pinned_app_id.as_deref(),
                    tab.chat_id
                ],
            )
            .db()?;
        Ok(true)
    }

    pub fn delete_browser_tab(&self, id: u64) -> AppResult<()> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute("DELETE FROM browser_tabs WHERE id = ?1", params![id as i64])
            .db()?;
        Ok(())
    }

    pub fn set_active_browser_tab(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        active_tab_id: Option<u64>,
    ) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pid = project_id.unwrap_or("");
        let tx = connection.transaction().db()?;
        tx.execute(
            "UPDATE browser_tabs SET is_active = 0
             WHERE is_active != 0 AND chat_id IS ?2 AND (?2 IS NOT NULL OR project_id = ?1)",
            params![pid, chat_id],
        )
        .db()?;
        if let Some(id) = active_tab_id {
            tx.execute(
                "UPDATE browser_tabs SET is_active = 1 WHERE id = ?1",
                params![id as i64],
            )
            .db()?;
        }
        tx.commit().db()?;
        Ok(())
    }

    /// Deletes persisted tabs belonging to removed projects (`P3-7`), keeping projectless (`""`)
    /// tabs and any tab whose `project_id` is in `valid_project_ids`.
    pub fn prune_browser_tabs_for_missing_projects(
        &self,
        valid_project_ids: &[String],
    ) -> AppResult<usize> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = connection.transaction().db()?;
        let stored: Vec<(i64, String)> = {
            let mut stmt = tx
                .prepare("SELECT id, project_id FROM browser_tabs WHERE project_id != ''")
                .db()?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .db()?;
            rows.collect::<Result<Vec<_>, _>>().db()?
        };
        let mut removed = 0usize;
        for (id, pid) in stored {
            if !valid_project_ids.iter().any(|v| v == &pid) {
                tx.execute("DELETE FROM browser_tabs WHERE id = ?1", params![id])
                    .db()?;
                removed += 1;
            }
        }
        tx.commit().db()?;
        Ok(removed)
    }
}
