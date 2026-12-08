use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_GOALS_PER_CHAT: usize = 32;
const MAX_OBJECTIVE_BYTES: usize = 512;
const MAX_REASON_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatGoalRecord {
    pub id: String,
    pub objective: String,
    pub status: String,
    pub iterations: u32,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reason: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS chat_goals (
               chat_id TEXT NOT NULL,
               goal_id TEXT NOT NULL,
               objective TEXT NOT NULL,
               status TEXT NOT NULL,
               iterations INTEGER NOT NULL,
               created_at_ms INTEGER NOT NULL,
               completed_at_ms INTEGER,
               last_reason TEXT,
               PRIMARY KEY (chat_id, goal_id)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS idx_chat_goals_chat_order
               ON chat_goals(chat_id, created_at_ms DESC);",
        )
        .db()?;
    Ok(())
}

fn clip(raw: &str, max: usize) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .collect();
    if clean.len() <= max {
        return clean;
    }
    let mut end = max;
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_owned()
}

fn validate_chat_id(chat_id: &str) -> AppResult<&str> {
    let trimmed = chat_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest("invalid chat identifier".into()));
    }
    Ok(trimmed)
}

fn normalize_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "active" | "running" => "active",
        "paused" => "paused",
        "completed" | "done" => "completed",
        "cancelled" | "canceled" | "cleared" => "cancelled",
        "failed" | "stopped" => "failed",
        _ => "active",
    }
}

impl SettingsStore {
    pub fn list_chat_goals(&self, chat_id: &str) -> AppResult<Vec<ChatGoalRecord>> {
        let chat_id = validate_chat_id(chat_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = connection
            .prepare(
                "SELECT goal_id, objective, status, iterations, created_at_ms, completed_at_ms, last_reason
                 FROM chat_goals
                 WHERE chat_id = ?1
                 ORDER BY CASE WHEN status IN ('active', 'paused') THEN 0 ELSE 1 END,
                          created_at_ms DESC
                 LIMIT ?2",
            )
            .db()?;
        let rows = stmt
            .query_map(params![chat_id, MAX_GOALS_PER_CHAT as i64], |row| {
                Ok(ChatGoalRecord {
                    id: row.get(0)?,
                    objective: row.get(1)?,
                    status: row.get(2)?,
                    iterations: row.get::<_, i64>(3)?.max(0) as u32,
                    created_at_ms: row.get(4)?,
                    completed_at_ms: row.get(5)?,
                    last_reason: row.get(6)?,
                })
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.db()?);
        }
        Ok(out)
    }

    pub fn upsert_chat_goal(&self, chat_id: &str, record: ChatGoalRecord) -> AppResult<()> {
        let chat_id = validate_chat_id(chat_id)?;
        let goal_id = clip(&record.id, 64);
        let objective = clip(&record.objective, MAX_OBJECTIVE_BYTES);
        if goal_id.is_empty() || objective.is_empty() {
            return Ok(());
        }
        let status = normalize_status(&record.status);
        let last_reason = record
            .last_reason
            .as_deref()
            .map(|r| clip(r, MAX_REASON_BYTES))
            .filter(|r| !r.is_empty());
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = connection.unchecked_transaction().db()?;
        if matches!(status, "active" | "paused") {
            tx.execute(
                "UPDATE chat_goals
                 SET status = 'cancelled',
                     completed_at_ms = COALESCE(completed_at_ms, ?3)
                 WHERE chat_id = ?1 AND goal_id != ?2 AND status IN ('active', 'paused')",
                params![chat_id, goal_id, record.created_at_ms],
            )
            .db()?;
        }
        tx.execute(
            "INSERT INTO chat_goals (
               chat_id, goal_id, objective, status, iterations, created_at_ms, completed_at_ms, last_reason
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(chat_id, goal_id) DO UPDATE SET
               objective = excluded.objective,
               status = excluded.status,
               iterations = excluded.iterations,
               completed_at_ms = CASE
                 WHEN excluded.status IN ('active', 'paused') THEN NULL
                 ELSE COALESCE(excluded.completed_at_ms, chat_goals.completed_at_ms)
               END,
               last_reason = CASE
                 WHEN excluded.status IN ('active', 'paused') THEN excluded.last_reason
                 ELSE COALESCE(excluded.last_reason, chat_goals.last_reason)
               END",
            params![
                chat_id,
                goal_id,
                objective,
                status,
                i64::from(record.iterations),
                record.created_at_ms,
                record.completed_at_ms,
                last_reason,
            ],
        )
        .db()?;
        tx.execute(
            "DELETE FROM chat_goals
             WHERE chat_id = ?1 AND goal_id IN (
               SELECT goal_id FROM chat_goals
               WHERE chat_id = ?1
               ORDER BY created_at_ms DESC
               LIMIT -1 OFFSET ?2
             )",
            params![chat_id, MAX_GOALS_PER_CHAT as i64],
        )
        .db()?;
        tx.commit().db()?;
        Ok(())
    }

    pub fn cancel_active_chat_goals(
        &self,
        chat_id: &str,
        completed_at_ms: i64,
        reason: Option<&str>,
    ) -> AppResult<()> {
        self.settle_active_chat_goals(chat_id, "cancelled", completed_at_ms, reason)
    }

    pub fn complete_active_chat_goals(
        &self,
        chat_id: &str,
        completed_at_ms: i64,
        reason: Option<&str>,
    ) -> AppResult<()> {
        self.settle_active_chat_goals(chat_id, "completed", completed_at_ms, reason)
    }

    fn settle_active_chat_goals(
        &self,
        chat_id: &str,
        status: &'static str,
        completed_at_ms: i64,
        reason: Option<&str>,
    ) -> AppResult<()> {
        let chat_id = validate_chat_id(chat_id)?;
        let reason = reason
            .map(|r| clip(r, MAX_REASON_BYTES))
            .filter(|r| !r.is_empty());
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "UPDATE chat_goals
                 SET status = ?4,
                     completed_at_ms = COALESCE(completed_at_ms, ?2),
                     last_reason = COALESCE(?3, last_reason)
                 WHERE chat_id = ?1 AND status IN ('active', 'paused')",
                params![chat_id, completed_at_ms, reason, status],
            )
            .db()?;
        Ok(())
    }

    pub fn retain_overview_chats<F>(&self, mut exists: F) -> AppResult<()>
    where
        F: FnMut(&str) -> AppResult<bool>,
    {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = connection
            .prepare(
                "SELECT chat_id FROM chat_goals
                 UNION SELECT chat_id FROM chat_pull_requests
                 UNION SELECT chat_id FROM agent_overview_state",
            )
            .db()?;
        let ids: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        drop(stmt);
        for chat_id in ids {
            if !exists(&chat_id)? {
                let _ = connection.execute("DELETE FROM chat_goals WHERE chat_id=?1", [&chat_id]);
                let _ = connection.execute(
                    "DELETE FROM chat_pull_requests WHERE chat_id=?1",
                    [&chat_id],
                );
                let _ = connection.execute(
                    "DELETE FROM agent_overview_state WHERE chat_id=?1",
                    [&chat_id],
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_goals_fifo_caps_at_32_and_completes_active_goals() {
        let store = SettingsStore::in_memory().unwrap();
        for i in 0..40 {
            store
                .upsert_chat_goal(
                    "chat-g",
                    ChatGoalRecord {
                        id: format!("goal-{i}"),
                        objective: format!("Objective {i}"),
                        status: if i == 39 { "active" } else { "completed" }.into(),
                        iterations: i as u32,
                        created_at_ms: 1_000 + i,
                        completed_at_ms: (i < 39).then_some(2_000 + i),
                        last_reason: None,
                    },
                )
                .unwrap();
        }
        let rows = store.list_chat_goals("chat-g").unwrap();
        assert_eq!(rows.len(), MAX_GOALS_PER_CHAT);
        assert_eq!(rows[0].id, "goal-39");
        assert_eq!(rows[0].status, "active");

        store
            .complete_active_chat_goals("chat-g", 9_999, Some("Cleared"))
            .unwrap();
        let after = store.list_chat_goals("chat-g").unwrap();
        assert_eq!(after[0].status, "completed");
        assert_eq!(after[0].completed_at_ms, Some(9_999));

        store
            .upsert_chat_goal(
                "chat-g",
                ChatGoalRecord {
                    id: "goal-pause".into(),
                    objective: "Ship cleanly".into(),
                    status: "paused".into(),
                    iterations: 2,
                    created_at_ms: 10_000,
                    completed_at_ms: None,
                    last_reason: Some("budget limit".into()),
                },
            )
            .unwrap();
        let paused = store.list_chat_goals("chat-g").unwrap();
        assert_eq!(paused[0].id, "goal-pause");
        assert_eq!(paused[0].last_reason.as_deref(), Some("budget limit"));
    }
}
