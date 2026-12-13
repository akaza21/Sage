//! Persisted sidebar row enrichment toggles, done-chat state, and Done tray height.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_DONE_CHATS: usize = 500;
const DEFAULT_DONE_TRAY_HEIGHT: f32 = 148.0;

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidebarEnrichment {
    #[serde(default = "default_true")]
    pub show_project: bool,
    #[serde(default = "default_true")]
    pub show_device: bool,
    #[serde(default = "default_true")]
    pub show_pr: bool,
    #[serde(default = "default_true")]
    pub show_harness: bool,
    #[serde(default = "default_true")]
    pub show_diff_stats: bool,
    #[serde(default = "default_true")]
    pub show_hover_overview: bool,
}

impl Default for SidebarEnrichment {
    fn default() -> Self {
        Self {
            show_project: true,
            show_device: true,
            show_pr: true,
            show_harness: true,
            show_diff_stats: true,
            show_hover_overview: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS sidebar_enrichment (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               show_project INTEGER NOT NULL DEFAULT 1 CHECK (show_project IN (0, 1)),
               show_device INTEGER NOT NULL DEFAULT 1 CHECK (show_device IN (0, 1)),
               show_pr INTEGER NOT NULL DEFAULT 1 CHECK (show_pr IN (0, 1)),
               show_harness INTEGER NOT NULL DEFAULT 1 CHECK (show_harness IN (0, 1)),
               show_diff_stats INTEGER NOT NULL DEFAULT 1 CHECK (show_diff_stats IN (0, 1)),
               show_hover_overview INTEGER NOT NULL DEFAULT 1 CHECK (show_hover_overview IN (0, 1)),
               done_tray_height REAL NOT NULL DEFAULT 148.0
             ) STRICT;
             CREATE TABLE IF NOT EXISTS done_chats (
               chat_id TEXT PRIMARY KEY,
               marked_at_ms INTEGER NOT NULL
             ) STRICT;",
        )
        .db()?;
    // Additive column upgrades for existing profiles created before these fields existed.
    let _ = connection.execute(
        "ALTER TABLE sidebar_enrichment ADD COLUMN show_hover_overview INTEGER NOT NULL DEFAULT 1 CHECK (show_hover_overview IN (0, 1))",
        [],
    );
    let _ = connection.execute(
        "ALTER TABLE sidebar_enrichment ADD COLUMN done_tray_height REAL NOT NULL DEFAULT 148.0",
        [],
    );
    Ok(())
}

impl SettingsStore {
    pub fn sidebar_enrichment(&self) -> AppResult<SidebarEnrichment> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT show_project, show_device, show_pr, show_harness, show_diff_stats, show_hover_overview
                 FROM sidebar_enrichment WHERE singleton = 1",
                [],
                |r| {
                    Ok(SidebarEnrichment {
                        show_project: r.get::<_, i64>(0)? != 0,
                        show_device: r.get::<_, i64>(1)? != 0,
                        show_pr: r.get::<_, i64>(2)? != 0,
                        show_harness: r.get::<_, i64>(3)? != 0,
                        show_diff_stats: r.get::<_, i64>(4)? != 0,
                        show_hover_overview: r.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()
            .db()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_sidebar_enrichment(&self, value: SidebarEnrichment) -> AppResult<SidebarEnrichment> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO sidebar_enrichment(
                   singleton, show_project, show_device, show_pr, show_harness, show_diff_stats, show_hover_overview
                 ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(singleton) DO UPDATE SET
                   show_project = excluded.show_project,
                   show_device = excluded.show_device,
                   show_pr = excluded.show_pr,
                   show_harness = excluded.show_harness,
                   show_diff_stats = excluded.show_diff_stats,
                   show_hover_overview = excluded.show_hover_overview",
                params![
                    i64::from(value.show_project),
                    i64::from(value.show_device),
                    i64::from(value.show_pr),
                    i64::from(value.show_harness),
                    i64::from(value.show_diff_stats),
                    i64::from(value.show_hover_overview),
                ],
            )
            .db()?;
        Ok(value)
    }

    pub fn done_tray_height(&self) -> AppResult<f32> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let height: Option<f64> = connection
            .query_row(
                "SELECT done_tray_height FROM sidebar_enrichment WHERE singleton = 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        Ok(height
            .map(|h| h as f32)
            .filter(|h| h.is_finite() && *h >= 96.0 && *h <= 340.0)
            .unwrap_or(DEFAULT_DONE_TRAY_HEIGHT))
    }

    pub fn set_done_tray_height(&self, height: f32) -> AppResult<()> {
        let clamped = if height.is_finite() {
            height.clamp(96.0, 340.0)
        } else {
            DEFAULT_DONE_TRAY_HEIGHT
        };
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO sidebar_enrichment(singleton, done_tray_height)
                 VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET done_tray_height = excluded.done_tray_height",
                params![f64::from(clamped)],
            )
            .db()?;
        Ok(())
    }

    pub fn done_chat_ids(&self) -> AppResult<HashSet<String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = connection
            .prepare("SELECT chat_id FROM done_chats ORDER BY marked_at_ms DESC LIMIT ?1")
            .db()?;
        let rows = stmt
            .query_map(params![MAX_DONE_CHATS as i64], |r| r.get::<_, String>(0))
            .db()?;
        let mut out = HashSet::new();
        for id in rows {
            out.insert(id.db()?);
        }
        Ok(out)
    }

    pub fn set_chat_done(&self, chat_id: &str, done: bool) -> AppResult<()> {
        let chat_id = chat_id.trim();
        if chat_id.is_empty() || chat_id.len() > 256 {
            return Ok(());
        }
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if done {
            let now = sage_core::time::now_millis();
            connection
                .execute(
                    "INSERT INTO done_chats(chat_id, marked_at_ms) VALUES (?1, ?2)
                     ON CONFLICT(chat_id) DO UPDATE SET marked_at_ms = excluded.marked_at_ms",
                    params![chat_id, now],
                )
                .db()?;
            let _ = connection.execute(
                "DELETE FROM done_chats WHERE chat_id NOT IN (
                   SELECT chat_id FROM done_chats ORDER BY marked_at_ms DESC LIMIT ?1
                 )",
                params![MAX_DONE_CHATS as i64],
            );
        } else {
            connection
                .execute(
                    "DELETE FROM done_chats WHERE chat_id = ?1",
                    params![chat_id],
                )
                .db()?;
        }
        Ok(())
    }
}
