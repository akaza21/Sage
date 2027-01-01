use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::columns::add_column;
use sage_db::query::Query;
use sage_domain::harness::ModelOption;

use super::SettingsStore;

pub(super) const MAX_REMEMBERED_LISTINGS: i64 = 16;
const MAX_LISTING_BYTES: usize = 64 * 1024;
const MAX_HARNESS_ID_BYTES: usize = 256;
const MAX_FINGERPRINT_BYTES: usize = 512;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS harness_model_listings (
           harness_id TEXT PRIMARY KEY
             CHECK (length(CAST(harness_id AS BLOB)) BETWEEN 1 AND 256),
           models_json TEXT NOT NULL
             CHECK (json_valid(models_json) AND length(CAST(models_json AS BLOB)) <= 65536),
           saved_at INTEGER NOT NULL
         ) STRICT;",
    )?;
    add_column(connection, "harness_model_listings", "fingerprint", "TEXT")
}

fn decode_models(stored: Option<String>) -> Vec<ModelOption> {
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
    models
}

impl SettingsStore {
    pub fn remembered_harness_models(&self, harness_id: &str) -> AppResult<Vec<ModelOption>> {
        let connection = self.read_connection();
        let stored = connection.maybe(
            "SELECT models_json FROM harness_model_listings WHERE harness_id = ?1",
            [harness_id],
            |row| row.get::<_, String>(0),
        )?;
        Ok(decode_models(stored))
    }

    /// Returns cached models only when the recorded probe fingerprint matches
    /// `(binary_path, version, config_dir/identity)` so unchanged warm reopens
    /// skip CLI re-probing while binary/version/auth changes invalidate cleanly (#1436).
    pub fn remembered_harness_models_for_fingerprint(
        &self,
        harness_id: &str,
        fingerprint: &str,
    ) -> AppResult<Option<Vec<ModelOption>>> {
        if fingerprint.is_empty() || fingerprint.len() > MAX_FINGERPRINT_BYTES {
            return Ok(None);
        }
        let connection = self.read_connection();
        let stored = connection.maybe(
            "SELECT models_json FROM harness_model_listings
             WHERE harness_id = ?1 AND fingerprint = ?2",
            params![harness_id, fingerprint],
            |row| row.get::<_, String>(0),
        )?;
        Ok(stored.map(|json| decode_models(Some(json))))
    }

    pub fn remember_harness_models(
        &self,
        harness_id: &str,
        models: &[ModelOption],
        now_millis: i64,
    ) -> AppResult<()> {
        self.remember_harness_models_inner(harness_id, models, now_millis, None)
    }

    pub fn remember_harness_models_with_fingerprint(
        &self,
        harness_id: &str,
        models: &[ModelOption],
        now_millis: i64,
        fingerprint: &str,
    ) -> AppResult<()> {
        let fp = (!fingerprint.is_empty() && fingerprint.len() <= MAX_FINGERPRINT_BYTES)
            .then_some(fingerprint);
        self.remember_harness_models_inner(harness_id, models, now_millis, fp)
    }

    /// Clears the persisted probe fingerprint for `harness_id` while retaining the last known
    /// model list as an instant UI fallback, forcing the next prewarm after sign-in to re-probe (#1436).
    pub fn invalidate_harness_model_fingerprint(&self, harness_id: &str) -> AppResult<()> {
        if harness_id.is_empty() || harness_id.len() > MAX_HARNESS_ID_BYTES {
            return Ok(());
        }
        self.change(|transaction| {
            transaction.run(
                "UPDATE harness_model_listings SET fingerprint = NULL WHERE harness_id = ?1",
                [harness_id],
            )?;
            Ok(())
        })
    }

    fn remember_harness_models_inner(
        &self,
        harness_id: &str,
        models: &[ModelOption],
        now_millis: i64,
        fingerprint: Option<&str>,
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
        self.change(|transaction| {
            transaction.run(
                "INSERT INTO harness_model_listings(harness_id, models_json, saved_at, fingerprint)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(harness_id) DO UPDATE SET
                       models_json = excluded.models_json,
                       saved_at = excluded.saved_at,
                       fingerprint = COALESCE(excluded.fingerprint, harness_model_listings.fingerprint)",
                params![harness_id, json, now_millis, fingerprint],
            )?;
            transaction.run(
                "DELETE FROM harness_model_listings WHERE harness_id NOT IN (
                       SELECT harness_id FROM harness_model_listings
                       ORDER BY saved_at DESC, harness_id LIMIT ?1)",
                [MAX_REMEMBERED_LISTINGS],
            )?;
            Ok(())
        })
    }
}
