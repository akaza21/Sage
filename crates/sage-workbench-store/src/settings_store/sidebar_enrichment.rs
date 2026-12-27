//! Persisted sidebar row enrichment toggles, done-chat state, and Done tray height.

use std::collections::HashSet;

use rusqlite::{Connection, params};
use sage_acp_store::MAX_RESTORED_TABS;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;
use sage_project::MAX_PROJECTS;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;
use crate::named::Named;

const SHOWN: SingleRow = SingleRow {
    table: "sidebar_enrichment",
    columns: &[
        "show_project",
        "show_device",
        "show_pr",
        "show_harness",
        "show_diff_stats",
        "show_hover_overview",
    ],
};
const THREAD_ORDER: SingleRow = SingleRow {
    table: "sidebar_enrichment",
    columns: &["inbox_sort_by"],
};
const SHOW_BRANCHES: SingleRow = SingleRow {
    table: "sidebar_enrichment",
    columns: &["show_branches"],
};

pub(super) const MAX_MARKED_CHATS: i64 = MAX_PROJECTS * MAX_RESTORED_TABS as i64;
const DONE_CHATS: &str = "done_chats";
const PLANNING_CHATS: &str = "planning_chats";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThreadOrder {
    #[default]
    LastActivity,
    Created,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SidebarEnrichment {
    pub show_project: bool,
    pub show_device: bool,
    pub show_pr: bool,
    pub show_harness: bool,
    pub show_diff_stats: bool,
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
        .script(
            "CREATE TABLE IF NOT EXISTS sidebar_enrichment (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               show_project INTEGER NOT NULL DEFAULT 1 CHECK (show_project IN (0, 1)),
               show_device INTEGER NOT NULL DEFAULT 1 CHECK (show_device IN (0, 1)),
               show_branches INTEGER NOT NULL DEFAULT 1 CHECK (show_branches IN (0, 1)),
               show_pr INTEGER NOT NULL DEFAULT 1 CHECK (show_pr IN (0, 1)),
               show_harness INTEGER NOT NULL DEFAULT 1 CHECK (show_harness IN (0, 1)),
               show_diff_stats INTEGER NOT NULL DEFAULT 1 CHECK (show_diff_stats IN (0, 1)),
               show_hover_overview INTEGER NOT NULL DEFAULT 1 CHECK (show_hover_overview IN (0, 1)),
               inbox_group_by TEXT NOT NULL DEFAULT 'status' CHECK (inbox_group_by IN ('status', 'project', 'none')),
               inbox_sort_by TEXT NOT NULL DEFAULT 'lastActivity' CHECK (inbox_sort_by IN ('lastActivity', 'created')),
               inbox_filter TEXT NOT NULL DEFAULT 'all' CHECK (inbox_filter IN ('all', 'needsAttention', 'working', 'hasPr')),
               done_tray_height REAL NOT NULL DEFAULT 148.0
             ) STRICT;
             CREATE TABLE IF NOT EXISTS done_chats (
               chat_id TEXT PRIMARY KEY,
               marked_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS planning_chats (
               chat_id TEXT PRIMARY KEY,
               marked_at_ms INTEGER NOT NULL
             ) STRICT;",
        )?;
    // Additive column upgrades for existing profiles created before these fields existed.
    for sql in [
        "ALTER TABLE sidebar_enrichment ADD COLUMN show_hover_overview INTEGER NOT NULL DEFAULT 1 CHECK (show_hover_overview IN (0, 1))",
        "ALTER TABLE sidebar_enrichment ADD COLUMN done_tray_height REAL NOT NULL DEFAULT 148.0",
        "ALTER TABLE sidebar_enrichment ADD COLUMN show_branches INTEGER NOT NULL DEFAULT 1 CHECK (show_branches IN (0, 1))",
        "ALTER TABLE sidebar_enrichment ADD COLUMN inbox_group_by TEXT NOT NULL DEFAULT 'status' CHECK (inbox_group_by IN ('status', 'project', 'none'))",
        "ALTER TABLE sidebar_enrichment ADD COLUMN inbox_sort_by TEXT NOT NULL DEFAULT 'lastActivity' CHECK (inbox_sort_by IN ('lastActivity', 'created'))",
        "ALTER TABLE sidebar_enrichment ADD COLUMN inbox_filter TEXT NOT NULL DEFAULT 'all' CHECK (inbox_filter IN ('all', 'needsAttention', 'working', 'hasPr'))",
    ] {
        let _ = connection.execute(sql, []);
    }
    Ok(())
}

impl SettingsStore {
    pub fn sidebar_enrichment(&self) -> AppResult<SidebarEnrichment> {
        let stored = SHOWN.read(&self.read_connection(), |row| {
            Ok(SidebarEnrichment {
                show_project: row.get(0)?,
                show_device: row.get(1)?,
                show_pr: row.get(2)?,
                show_harness: row.get(3)?,
                show_diff_stats: row.get(4)?,
                show_hover_overview: row.get(5)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_sidebar_enrichment(&self, value: SidebarEnrichment) -> AppResult<SidebarEnrichment> {
        SHOWN.save(
            &self.lock(),
            params![
                value.show_project,
                value.show_device,
                value.show_pr,
                value.show_harness,
                value.show_diff_stats,
                value.show_hover_overview,
            ],
        )?;
        Ok(value)
    }

    pub fn thread_order(&self) -> AppResult<ThreadOrder> {
        let stored = THREAD_ORDER.read(&self.lock(), |row| row.get(0))?;
        Ok(stored.map_or_else(ThreadOrder::default, |Named(order)| order))
    }

    pub fn set_thread_order(&self, order: ThreadOrder) -> AppResult<()> {
        THREAD_ORDER.save(&self.lock(), [Named(order)])
    }

    pub fn show_branches(&self) -> AppResult<bool> {
        SHOW_BRANCHES.choice(&self.lock())
    }

    pub fn set_show_branches(&self, show: bool) -> AppResult<()> {
        SHOW_BRANCHES.save(&self.lock(), [show])
    }

    pub fn done_chat_ids(&self) -> AppResult<HashSet<String>> {
        self.marked_chats(DONE_CHATS)
    }

    pub fn planning_chat_ids(&self) -> AppResult<HashSet<String>> {
        self.marked_chats(PLANNING_CHATS)
    }

    pub fn set_chat_planning(&self, chat_id: &str, planning: bool) -> AppResult<()> {
        let planning_at = planning.then(sage_core::time::now_millis);
        self.set_marked_at(PLANNING_CHATS, [(chat_id, planning_at)])
    }

    fn marked_chats(&self, table: &str) -> AppResult<HashSet<String>> {
        read_marked_chats(&self.read_connection(), table)
    }

    pub fn reopen_done_before<'a>(
        &self,
        results: impl Iterator<Item = (&'a str, i64)>,
    ) -> AppResult<Vec<String>> {
        let connection = self.lock();
        let mut reopen = connection
            .prepare("DELETE FROM done_chats WHERE chat_id = ?1 AND marked_at_ms < ?2")
            .db()?;
        let mut reopened = Vec::new();
        for (chat_id, finished_at) in results {
            if reopen.execute(params![chat_id, finished_at]).db()? > 0 {
                reopened.push(chat_id.to_owned());
            }
        }
        Ok(reopened)
    }

    pub fn set_chat_done(&self, chat_id: &str, done: bool) -> AppResult<()> {
        let done_at = done.then(sage_core::time::now_millis);
        self.set_done_at([(chat_id, done_at)])
    }

    pub fn set_done_at<'a>(
        &self,
        chats: impl IntoIterator<Item = (&'a str, Option<i64>)>,
    ) -> AppResult<()> {
        self.set_marked_at(DONE_CHATS, chats)
    }

    fn set_marked_at<'a>(
        &self,
        table: &str,
        chats: impl IntoIterator<Item = (&'a str, Option<i64>)>,
    ) -> AppResult<()> {
        self.change(|transaction| {
            for (chat_id, done_at) in chats {
                let chat_id = chat_id.trim();
                if chat_id.is_empty() || chat_id.len() > 256 {
                    continue;
                }
                if let Some(done_at) = done_at {
                    transaction
                        .prepare_cached(&format!(
                            "INSERT INTO {table}(chat_id, marked_at_ms) VALUES (?1, ?2)
                         ON CONFLICT(chat_id) DO UPDATE SET marked_at_ms = excluded.marked_at_ms"
                        ))
                        .and_then(|mut mark| mark.execute(params![chat_id, done_at]))
                } else {
                    transaction
                        .prepare_cached(&format!("DELETE FROM {table} WHERE chat_id = ?1"))
                        .and_then(|mut reopen| reopen.execute([chat_id]))
                }
                .db()?;
            }
            transaction.run(
                &format!(
                    "DELETE FROM {table} WHERE chat_id NOT IN (
                       SELECT chat_id FROM {table} ORDER BY marked_at_ms DESC LIMIT ?1
                     )"
                ),
                params![MAX_MARKED_CHATS],
            )?;
            Ok(())
        })
    }
}

pub(super) fn read_marked_chats(
    connection: &Connection,
    table: &str,
) -> AppResult<HashSet<String>> {
    let newest = format!("SELECT chat_id FROM {table} ORDER BY marked_at_ms DESC LIMIT ?1");
    let chats = connection.rows(&newest, [MAX_MARKED_CHATS], |row| row.get(0))?;
    Ok(HashSet::from_iter(chats))
}
