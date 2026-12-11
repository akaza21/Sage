use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_domain::harness::ModelOption;

use super::SettingsStore;

pub(super) const MAX_REMEMBERED_LISTINGS: i64 = 16;
const MAX_LISTING_BYTES: usize = 64 * 1024;
const MAX_HARNESS_ID_BYTES: usize = 256;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS harness_model_listings (
           harness_id TEXT PRIMARY KEY
             CHECK (length(CAST(harness_id AS BLOB)) BETWEEN 1 AND 256),
           models_json TEXT NOT NULL
             CHECK (json_valid(models_json) AND length(CAST(models_json AS BLOB)) <= 65536),
           saved_at INTEGER NOT NULL
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn remembered_harness_models(&self, harness_id: &str) -> AppResult<Vec<ModelOption>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT models_json FROM harness_model_listings WHERE harness_id = ?1",
                [harness_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .db()?;
        let mut models: Vec<ModelOption> = stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();

        models.retain(|model| {
            !(model.id == "default" && model.name.eq_ignore_ascii_case("Default (recommended)"))
        });
        let needs_default = !models.iter().any(|model| model.is_default == Some(true));
        if needs_default && let Some(first) = models.first_mut() {
            first.is_default = Some(true);
        }
        Ok(models)
    }

    pub fn remember_harness_models(
        &self,
        harness_id: &str,
        models: &[ModelOption],
        now_millis: i64,
    ) -> AppResult<()> {
        let Ok(json) = serde_json::to_string(models) else {
            return Ok(());
        };
        if models.is_empty()
            || harness_id.is_empty()
            || harness_id.len() > MAX_HARNESS_ID_BYTES
            || json.len() > MAX_LISTING_BYTES
        {
            return Ok(());
        }
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO harness_model_listings(harness_id, models_json, saved_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(harness_id) DO UPDATE SET
                   models_json = excluded.models_json, saved_at = excluded.saved_at",
                params![harness_id, json, now_millis],
            )
            .db()?;
        connection
            .execute(
                "DELETE FROM harness_model_listings WHERE harness_id NOT IN (
                   SELECT harness_id FROM harness_model_listings
                   ORDER BY saved_at DESC, harness_id LIMIT ?1)",
                [MAX_REMEMBERED_LISTINGS],
            )
            .db()?;
        Ok(())
    }
}
