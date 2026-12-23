//! Persisted sidebar row enrichment toggles, done-chat state, and Done tray height.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_store::MAX_RESTORED_TABS;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_project::MAX_PROJECTS;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_DONE_CHATS: i64 = MAX_PROJECTS * MAX_RESTORED_TABS as i64;
const DEFAULT_DONE_TRAY_HEIGHT: f32 = 148.0;

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum InboxGroupBy {
    #[default]
    Status,
    Project,
    None,
}

impl InboxGroupBy {
    const fn as_key(self) -> &'static str {
        match self {
            Self::Status => SidebarEnrichment::GROUP_STATUS,
            Self::Project => SidebarEnrichment::GROUP_PROJECT,
            Self::None => SidebarEnrichment::GROUP_NONE,
        }
    }

    fn from_key(raw: &str) -> Option<Self> {
        match raw {
            SidebarEnrichment::GROUP_STATUS => Some(Self::Status),
            SidebarEnrichment::GROUP_PROJECT => Some(Self::Project),
            SidebarEnrichment::GROUP_NONE => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum InboxSortBy {
    #[default]
    LastActivity,
    Created,
}

impl InboxSortBy {
    const fn as_key(self) -> &'static str {
        match self {
            Self::LastActivity => SidebarEnrichment::SORT_LAST_ACTIVITY,
            Self::Created => SidebarEnrichment::SORT_CREATED,
        }
    }

    fn from_key(raw: &str) -> Option<Self> {
        match raw {
            SidebarEnrichment::SORT_LAST_ACTIVITY => Some(Self::LastActivity),
            SidebarEnrichment::SORT_CREATED => Some(Self::Created),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum InboxFilter {
    #[default]
    All,
    NeedsAttention,
    Working,
    HasPr,
}

impl InboxFilter {
    const fn as_key(self) -> &'static str {
        match self {
            Self::All => SidebarEnrichment::FILTER_ALL,
            Self::NeedsAttention => SidebarEnrichment::FILTER_NEEDS_ATTENTION,
            Self::Working => SidebarEnrichment::FILTER_WORKING,
            Self::HasPr => SidebarEnrichment::FILTER_HAS_PR,
        }
    }

    fn from_key(raw: &str) -> Option<Self> {
        match raw {
            SidebarEnrichment::FILTER_ALL => Some(Self::All),
            SidebarEnrichment::FILTER_NEEDS_ATTENTION => Some(Self::NeedsAttention),
            SidebarEnrichment::FILTER_WORKING => Some(Self::Working),
            SidebarEnrichment::FILTER_HAS_PR => Some(Self::HasPr),
            _ => None,
        }
    }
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

impl SidebarEnrichment {
    pub const GROUP_STATUS: &'static str = "status";
    pub const GROUP_PROJECT: &'static str = "project";
    pub const GROUP_NONE: &'static str = "none";

    pub const SORT_LAST_ACTIVITY: &'static str = "lastActivity";
    pub const SORT_CREATED: &'static str = "created";

    pub const FILTER_ALL: &'static str = "all";
    pub const FILTER_NEEDS_ATTENTION: &'static str = "needsAttention";
    pub const FILTER_WORKING: &'static str = "working";
    pub const FILTER_HAS_PR: &'static str = "hasPr";

    pub const DEFAULT_INBOX_PREFS: (&'static str, &'static str, &'static str, bool) = (
        Self::GROUP_STATUS,
        Self::SORT_LAST_ACTIVITY,
        Self::FILTER_ALL,
        true,
    );

    pub fn is_non_default_inbox_view(group_by: &str, sort_by: &str, filter: &str) -> bool {
        group_by != Self::GROUP_STATUS
            || sort_by != Self::SORT_LAST_ACTIVITY
            || filter != Self::FILTER_ALL
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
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
             ) STRICT;",
        )
        .db()?;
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

    /// Reads persisted Inbox display prefs: `(group_by, sort_by, filter, show_branches)`.
    pub fn sidebar_inbox_prefs(
        &self,
    ) -> AppResult<(&'static str, &'static str, &'static str, bool)> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT inbox_group_by, inbox_sort_by, inbox_filter, show_branches
                 FROM sidebar_enrichment WHERE singleton = 1",
                [],
                |r| {
                    let g: String = r.get(0)?;
                    let s: String = r.get(1)?;
                    let f: String = r.get(2)?;
                    let br = r.get::<_, i64>(3)? != 0;
                    Ok((
                        InboxGroupBy::from_key(&g).unwrap_or_default().as_key(),
                        InboxSortBy::from_key(&s).unwrap_or_default().as_key(),
                        InboxFilter::from_key(&f).unwrap_or_default().as_key(),
                        br,
                    ))
                },
            )
            .optional()
            .db()?;
        Ok(row.unwrap_or((
            SidebarEnrichment::GROUP_STATUS,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_ALL,
            true,
        )))
    }

    /// Partially updates persisted Inbox display prefs (ignoring unknown keys) and returns the stored tuple.
    pub fn update_sidebar_inbox_prefs(
        &self,
        group_by: Option<&str>,
        sort_by: Option<&str>,
        filter: Option<&str>,
        show_branches: Option<bool>,
    ) -> AppResult<(&'static str, &'static str, &'static str, bool)> {
        let (cur_g, cur_s, cur_f, cur_br) = self.sidebar_inbox_prefs()?;
        let next_g = group_by
            .and_then(InboxGroupBy::from_key)
            .map_or(cur_g, InboxGroupBy::as_key);
        let next_s = sort_by
            .and_then(InboxSortBy::from_key)
            .map_or(cur_s, InboxSortBy::as_key);
        let next_f = filter
            .and_then(InboxFilter::from_key)
            .map_or(cur_f, InboxFilter::as_key);
        let next_br = show_branches.unwrap_or(cur_br);
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO sidebar_enrichment(
                   singleton, inbox_group_by, inbox_sort_by, inbox_filter, show_branches
                 ) VALUES (1, ?1, ?2, ?3, ?4)
                 ON CONFLICT(singleton) DO UPDATE SET
                   inbox_group_by = excluded.inbox_group_by,
                   inbox_sort_by = excluded.inbox_sort_by,
                   inbox_filter = excluded.inbox_filter,
                   show_branches = excluded.show_branches",
                params![next_g, next_s, next_f, i64::from(next_br)],
            )
            .db()?;
        Ok((next_g, next_s, next_f, next_br))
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
            .query_map(params![MAX_DONE_CHATS], |r| r.get::<_, String>(0))
            .db()?;
        let mut out = HashSet::new();
        for id in rows {
            out.insert(id.db()?);
        }
        Ok(out)
    }

    pub fn reopen_done_before<'a>(
        &self,
        results: impl Iterator<Item = (&'a str, i64)>,
    ) -> AppResult<Vec<String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        for (chat_id, done_at) in chats {
            let chat_id = chat_id.trim();
            if chat_id.is_empty() || chat_id.len() > 256 {
                continue;
            }
            if let Some(done_at) = done_at {
                transaction
                    .prepare_cached(
                        "INSERT INTO done_chats(chat_id, marked_at_ms) VALUES (?1, ?2)
                         ON CONFLICT(chat_id) DO UPDATE SET marked_at_ms = excluded.marked_at_ms",
                    )
                    .and_then(|mut mark| mark.execute(params![chat_id, done_at]))
            } else {
                transaction
                    .prepare_cached("DELETE FROM done_chats WHERE chat_id = ?1")
                    .and_then(|mut reopen| reopen.execute([chat_id]))
            }
            .db()?;
        }
        transaction
            .execute(
                "DELETE FROM done_chats WHERE chat_id NOT IN (
                   SELECT chat_id FROM done_chats ORDER BY marked_at_ms DESC LIMIT ?1
                 )",
                params![MAX_DONE_CHATS],
            )
            .db()?;
        transaction.commit().db()
    }
}
