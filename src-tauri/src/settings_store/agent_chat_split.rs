//! Persistent per-project side-by-side Chat pair for Agent mode (max 2 Chats,
//! bounded to 32 projects LRU). Ephemeral `side-` and `sub-` Chats are rejected.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub const MAX_AGENT_CHAT_SPLITS: usize = 32;
const MIN_SPLIT_PERCENT: u8 = 30;
const MAX_SPLIT_PERCENT: u8 = 70;
const MAX_ID_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentChatSplit {
    pub project_id: String,
    pub primary_chat_id: String,
    pub secondary_chat_id: String,
    pub split_percent: u8,
}

fn validate_id(label: &str, value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_ID_BYTES {
        return Err(AppError::InvalidRequest(format!(
            "{label} must be between 1 and {MAX_ID_BYTES} bytes"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!(
            "{label} contains control characters"
        )));
    }
    Ok(())
}

fn validate_persistent_chat_id(label: &str, value: &str) -> AppResult<()> {
    validate_id(label, value)?;
    if value.starts_with("side-") || value.starts_with("sub-") {
        return Err(AppError::InvalidRequest(format!(
            "{label} cannot be a temporary or delegated chat"
        )));
    }
    Ok(())
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_chat_splits (
           project_id TEXT PRIMARY KEY CHECK (length(project_id) BETWEEN 1 AND 512),
           primary_chat_id TEXT NOT NULL CHECK (length(primary_chat_id) BETWEEN 1 AND 512),
           secondary_chat_id TEXT NOT NULL CHECK (
             length(secondary_chat_id) BETWEEN 1 AND 512
             AND secondary_chat_id <> primary_chat_id
           ),
           split_percent INTEGER NOT NULL DEFAULT 50 CHECK (split_percent BETWEEN 30 AND 70),
           updated_at INTEGER NOT NULL
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn agent_chat_split(&self, project_id: &str) -> AppResult<Option<AgentChatSplit>> {
        validate_id("project_id", project_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .query_row(
                "SELECT project_id, primary_chat_id, secondary_chat_id, split_percent
                 FROM agent_chat_splits
                 WHERE project_id = ?1",
                params![project_id],
                |row| {
                    Ok(AgentChatSplit {
                        project_id: row.get(0)?,
                        primary_chat_id: row.get(1)?,
                        secondary_chat_id: row.get(2)?,
                        split_percent: row.get(3)?,
                    })
                },
            )
            .optional()
            .db()
    }

    pub fn set_agent_chat_split(&self, mut record: AgentChatSplit) -> AppResult<AgentChatSplit> {
        validate_id("project_id", &record.project_id)?;
        validate_persistent_chat_id("primary_chat_id", &record.primary_chat_id)?;
        validate_persistent_chat_id("secondary_chat_id", &record.secondary_chat_id)?;
        if record.primary_chat_id == record.secondary_chat_id {
            return Err(AppError::InvalidRequest(
                "split chats must be distinct".into(),
            ));
        }
        record.split_percent = record
            .split_percent
            .clamp(MIN_SPLIT_PERCENT, MAX_SPLIT_PERCENT);

        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let latest: i64 = connection
            .query_row(
                "SELECT COALESCE(MAX(updated_at), 0) FROM agent_chat_splits",
                [],
                |row| row.get(0),
            )
            .db()?;
        let updated_at = now_millis().max(latest.saturating_add(1));
        connection
            .execute(
                "INSERT INTO agent_chat_splits (
                   project_id, primary_chat_id, secondary_chat_id, split_percent, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(project_id) DO UPDATE SET
                   primary_chat_id = excluded.primary_chat_id,
                   secondary_chat_id = excluded.secondary_chat_id,
                   split_percent = excluded.split_percent,
                   updated_at = excluded.updated_at",
                params![
                    record.project_id,
                    record.primary_chat_id,
                    record.secondary_chat_id,
                    record.split_percent,
                    updated_at,
                ],
            )
            .db()?;
        connection
            .execute(
                "DELETE FROM agent_chat_splits
                 WHERE project_id NOT IN (
                   SELECT project_id FROM agent_chat_splits
                   ORDER BY updated_at DESC, project_id ASC
                   LIMIT ?1
                 )",
                params![MAX_AGENT_CHAT_SPLITS as i64],
            )
            .db()?;
        Ok(record)
    }

    pub fn clear_agent_chat_split(&self, project_id: &str) -> AppResult<()> {
        validate_id("project_id", project_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "DELETE FROM agent_chat_splits WHERE project_id = ?1",
                params![project_id],
            )
            .db()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(project: &str, primary: &str, secondary: &str, split_percent: u8) -> AgentChatSplit {
        AgentChatSplit {
            project_id: project.to_owned(),
            primary_chat_id: primary.to_owned(),
            secondary_chat_id: secondary.to_owned(),
            split_percent,
        }
    }

    #[test]
    fn roundtrips_clamps_and_clears_across_reopen() {
        let directory =
            std::env::temp_dir().join(format!("sage-settings-chat-split-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.db");

        let stored = SettingsStore::open(&path)
            .unwrap()
            .set_agent_chat_split(sample("proj-1", "chat:a", "chat:b", 95))
            .unwrap();
        assert_eq!(stored.split_percent, 70);

        let reopened = SettingsStore::open(&path).unwrap();
        assert_eq!(reopened.agent_chat_split("proj-1").unwrap(), Some(stored));
        assert_eq!(reopened.agent_chat_split("proj-missing").unwrap(), None);

        let lowered = reopened
            .set_agent_chat_split(sample("proj-1", "chat:b", "chat:a", 12))
            .unwrap();
        assert_eq!(lowered.split_percent, 30);

        reopened.clear_agent_chat_split("proj-1").unwrap();
        assert_eq!(reopened.agent_chat_split("proj-1").unwrap(), None);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_identical_or_ephemeral_chat_ids() {
        let store = SettingsStore::in_memory().unwrap();
        assert!(
            store
                .set_agent_chat_split(sample("proj-1", "chat:a", "chat:a", 50))
                .is_err()
        );
        assert!(
            store
                .set_agent_chat_split(sample("proj-1", "side-1", "chat:a", 50))
                .is_err()
        );
        assert!(
            store
                .set_agent_chat_split(sample("proj-1", "chat:a", "sub-1", 50))
                .is_err()
        );
        assert!(
            store
                .set_agent_chat_split(sample("", "chat:a", "chat:b", 50))
                .is_err()
        );
    }

    #[test]
    fn prunes_oldest_projects_beyond_lru_cap() {
        let store = SettingsStore::in_memory().unwrap();
        for index in 0..=MAX_AGENT_CHAT_SPLITS {
            store
                .set_agent_chat_split(sample(&format!("proj-{index:02}"), "chat:a", "chat:b", 50))
                .unwrap();
        }
        assert_eq!(store.agent_chat_split("proj-00").unwrap(), None);
        assert!(store.agent_chat_split("proj-01").unwrap().is_some());
        assert!(
            store
                .agent_chat_split(&format!("proj-{MAX_AGENT_CHAT_SPLITS:02}"))
                .unwrap()
                .is_some()
        );
    }
}
