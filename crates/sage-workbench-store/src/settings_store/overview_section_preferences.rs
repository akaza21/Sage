use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_OVERVIEW_OPEN_CHATS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverviewSectionPreferences {
    pub progress: bool,
    pub pull_requests: bool,
    pub subagents: bool,
    pub background_tasks: bool,
    pub goals: bool,
    pub artifacts: bool,
    pub changed_files: bool,
    pub outputs: bool,
    pub sources: bool,
    pub session_details: bool,
    pub uploads: bool,
    pub show_active_tasks_footer: bool,
}

impl Default for OverviewSectionPreferences {
    fn default() -> Self {
        Self {
            progress: true,
            pull_requests: true,
            subagents: true,
            background_tasks: true,
            goals: true,
            artifacts: true,
            changed_files: true,
            outputs: true,
            sources: true,
            session_details: true,
            uploads: false,
            show_active_tasks_footer: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS overview_section_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               progress INTEGER NOT NULL CHECK (progress IN (0, 1)),
               pull_requests INTEGER NOT NULL CHECK (pull_requests IN (0, 1)),
               subagents INTEGER NOT NULL CHECK (subagents IN (0, 1)),
               background_tasks INTEGER NOT NULL CHECK (background_tasks IN (0, 1)),
               goals INTEGER NOT NULL CHECK (goals IN (0, 1)),
               artifacts INTEGER NOT NULL CHECK (artifacts IN (0, 1)),
               changed_files INTEGER NOT NULL CHECK (changed_files IN (0, 1)),
               outputs INTEGER NOT NULL CHECK (outputs IN (0, 1)),
               sources INTEGER NOT NULL CHECK (sources IN (0, 1)),
               session_details INTEGER NOT NULL CHECK (session_details IN (0, 1)),
               uploads INTEGER NOT NULL CHECK (uploads IN (0, 1)),
               show_active_tasks_footer INTEGER NOT NULL CHECK (show_active_tasks_footer IN (0, 1))
             ) STRICT;
             CREATE TABLE IF NOT EXISTS agent_overview_state (
               chat_id TEXT PRIMARY KEY,
               open INTEGER NOT NULL CHECK (open IN (0, 1)),
               updated_at_ms INTEGER NOT NULL
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

fn validate_chat_id(chat_id: &str) -> AppResult<&str> {
    let trimmed = chat_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest("invalid chat identifier".into()));
    }
    Ok(trimmed)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl SettingsStore {
    pub fn overview_section_preferences(&self) -> AppResult<OverviewSectionPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT progress, pull_requests, subagents, background_tasks, goals, artifacts,
                        changed_files, outputs, sources, session_details, uploads,
                        show_active_tasks_footer
                 FROM overview_section_preferences
                 WHERE singleton = 1",
                [],
                |row| {
                    Ok(OverviewSectionPreferences {
                        progress: row.get::<_, i64>(0)? != 0,
                        pull_requests: row.get::<_, i64>(1)? != 0,
                        subagents: row.get::<_, i64>(2)? != 0,
                        background_tasks: row.get::<_, i64>(3)? != 0,
                        goals: row.get::<_, i64>(4)? != 0,
                        artifacts: row.get::<_, i64>(5)? != 0,
                        changed_files: row.get::<_, i64>(6)? != 0,
                        outputs: row.get::<_, i64>(7)? != 0,
                        sources: row.get::<_, i64>(8)? != 0,
                        session_details: row.get::<_, i64>(9)? != 0,
                        uploads: row.get::<_, i64>(10)? != 0,
                        show_active_tasks_footer: row.get::<_, i64>(11)? != 0,
                    })
                },
            )
            .optional()
            .db()?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_overview_section_preferences(
        &self,
        prefs: OverviewSectionPreferences,
    ) -> AppResult<OverviewSectionPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO overview_section_preferences (
                   singleton, progress, pull_requests, subagents, background_tasks, goals,
                   artifacts, changed_files, outputs, sources, session_details, uploads,
                   show_active_tasks_footer
                 )
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(singleton) DO UPDATE SET
                   progress = excluded.progress,
                   pull_requests = excluded.pull_requests,
                   subagents = excluded.subagents,
                   background_tasks = excluded.background_tasks,
                   goals = excluded.goals,
                   artifacts = excluded.artifacts,
                   changed_files = excluded.changed_files,
                   outputs = excluded.outputs,
                   sources = excluded.sources,
                   session_details = excluded.session_details,
                   uploads = excluded.uploads,
                   show_active_tasks_footer = excluded.show_active_tasks_footer",
                params![
                    i64::from(prefs.progress),
                    i64::from(prefs.pull_requests),
                    i64::from(prefs.subagents),
                    i64::from(prefs.background_tasks),
                    i64::from(prefs.goals),
                    i64::from(prefs.artifacts),
                    i64::from(prefs.changed_files),
                    i64::from(prefs.outputs),
                    i64::from(prefs.sources),
                    i64::from(prefs.session_details),
                    i64::from(prefs.uploads),
                    i64::from(prefs.show_active_tasks_footer),
                ],
            )
            .db()?;
        Ok(prefs)
    }

    pub fn agent_overview_open(&self, chat_id: &str) -> AppResult<Option<bool>> {
        let chat_id = validate_chat_id(chat_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT open FROM agent_overview_state WHERE chat_id = ?1",
                params![chat_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .db()?;
        Ok(stored.map(|v| v != 0))
    }

    pub fn set_agent_overview_open(&self, chat_id: &str, open: bool) -> AppResult<bool> {
        let chat_id = validate_chat_id(chat_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO agent_overview_state (chat_id, open, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chat_id) DO UPDATE SET
                   open = excluded.open,
                   updated_at_ms = excluded.updated_at_ms",
                params![chat_id, i64::from(open), now_ms()],
            )
            .db()?;
        connection
            .execute(
                "DELETE FROM agent_overview_state
                 WHERE chat_id IN (
                   SELECT chat_id FROM agent_overview_state
                   ORDER BY updated_at_ms DESC
                   LIMIT -1 OFFSET ?1
                 )",
                params![MAX_OVERVIEW_OPEN_CHATS as i64],
            )
            .db()?;
        Ok(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_preferences_round_trip_and_lru_caps_chat_state() {
        let store = SettingsStore::in_memory().unwrap();
        let defaults = store.overview_section_preferences().unwrap();
        assert!(defaults.progress);
        assert!(defaults.goals);
        assert!(defaults.show_active_tasks_footer);
        assert!(defaults.outputs);
        assert!(!defaults.uploads);

        let updated = OverviewSectionPreferences {
            outputs: false,
            show_active_tasks_footer: false,
            ..defaults
        };
        assert_eq!(
            store.set_overview_section_preferences(updated).unwrap(),
            updated
        );
        assert_eq!(store.overview_section_preferences().unwrap(), updated);

        assert_eq!(store.agent_overview_open("chat-1").unwrap(), None);
        assert!(store.set_agent_overview_open("chat-1", true).unwrap());
        assert_eq!(store.agent_overview_open("chat-1").unwrap(), Some(true));
        for i in 0..140 {
            store
                .set_agent_overview_open(&format!("chat-lru-{i}"), i % 2 == 0)
                .unwrap();
        }
        let conn = store.0.lock().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_overview_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, MAX_OVERVIEW_OPEN_CHATS as i64);
    }
}
