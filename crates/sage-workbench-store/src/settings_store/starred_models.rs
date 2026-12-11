use std::collections::BTreeMap;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) const MAX_STARRED_MODELS_PER_BINDING: i64 = 50;
const MAX_BINDING_ID_BYTES: usize = 256;
const MAX_MODEL_ID_BYTES: usize = 512;
const MAX_TOTAL_ROWS: i64 = 500;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS starred_models (
           binding_id TEXT NOT NULL
             CHECK (length(CAST(binding_id AS BLOB)) BETWEEN 1 AND 256),
           model_id TEXT NOT NULL
             CHECK (length(CAST(model_id AS BLOB)) BETWEEN 1 AND 512),
           starred_at INTEGER NOT NULL,
           PRIMARY KEY (binding_id, model_id)
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

fn validate_key(field: &str, value: &str, max_bytes: usize) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > max_bytes || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!("invalid {field}")));
    }
    Ok(trimmed.to_owned())
}

impl SettingsStore {
    pub fn starred_models(&self) -> AppResult<BTreeMap<String, Vec<String>>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare(
                "SELECT binding_id, model_id FROM starred_models
                 ORDER BY binding_id ASC, starred_at DESC, model_id ASC
                 LIMIT ?1",
            )
            .db()?;
        let rows = statement
            .query_map([MAX_TOTAL_ROWS], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .db()?;
        let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (binding_id, model_id) = row.db()?;
            result.entry(binding_id).or_default().push(model_id);
        }
        Ok(result)
    }

    pub fn set_model_starred(
        &self,
        binding_id: &str,
        model_id: &str,
        starred: bool,
        now_millis: i64,
    ) -> AppResult<Vec<String>> {
        let binding_id = validate_key("bindingId", binding_id, MAX_BINDING_ID_BYTES)?;
        let model_id = validate_key("modelId", model_id, MAX_MODEL_ID_BYTES)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if starred {
            connection
                .execute(
                    "INSERT INTO starred_models(binding_id, model_id, starred_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(binding_id, model_id) DO UPDATE SET starred_at = excluded.starred_at",
                    params![binding_id, model_id, now_millis],
                )
                .db()?;
            connection
                .execute(
                    "DELETE FROM starred_models
                     WHERE binding_id = ?1
                       AND model_id NOT IN (
                         SELECT model_id FROM starred_models
                         WHERE binding_id = ?1
                         ORDER BY starred_at DESC, model_id ASC
                         LIMIT ?2
                       )",
                    params![binding_id, MAX_STARRED_MODELS_PER_BINDING],
                )
                .db()?;
        } else {
            connection
                .execute(
                    "DELETE FROM starred_models WHERE binding_id = ?1 AND model_id = ?2",
                    params![binding_id, model_id],
                )
                .db()?;
        }
        query_binding_models(&connection, &binding_id)
    }
}

fn query_binding_models(connection: &Connection, binding_id: &str) -> AppResult<Vec<String>> {
    let mut statement = connection
        .prepare(
            "SELECT model_id FROM starred_models
             WHERE binding_id = ?1
             ORDER BY starred_at DESC, model_id ASC
             LIMIT ?2",
        )
        .db()?;
    let rows = statement
        .query_map(params![binding_id, MAX_STARRED_MODELS_PER_BINDING], |row| {
            row.get::<_, String>(0)
        })
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}
