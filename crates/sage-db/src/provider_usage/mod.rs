mod queries;
mod schema;
#[cfg(test)]
mod tests;
mod types;

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;

use queries::{prune_quota_harnesses, prune_spend_rows};
use schema::{configure_connection, reject_sidecar_aliases};

pub use types::{
    DAY_MS, HarnessQuotaRecord, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES,
    MAX_QUOTA_HARNESSES, MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, ProviderSpendSummary,
    ProviderUsageSummary, QuotaWindowInput, QuotaWindowSummary, SPEND_RETENTION_MS,
    SpendBudgetInput, SpendWindowTotals, TurnSpendInput, WEEK_MS, derive_provider_from_model,
    provider_display_label,
};

use types::{clamp_percent, normalize_provider_alias, sanitize_cap, sanitize_usd, truncate_utf8};

#[derive(Debug, Clone)]
pub struct ProviderUsageStore {
    connection: Arc<Mutex<Connection>>,
}

impl ProviderUsageStore {
    pub fn open_for_database_path(database_path: &Path) -> AppResult<Self> {
        if database_path == Path::new(":memory:") {
            return Self::open_in_memory();
        }
        let profile_dir = database_path.parent().ok_or_else(|| {
            AppError::InvalidRequest("database path must have a parent directory".into())
        })?;
        Self::open_in_directory(profile_dir)
    }

    pub fn open_in_directory(profile_dir: &Path) -> AppResult<Self> {
        let usage_path = profile_dir.join("provider-usage.db");
        reject_sidecar_aliases(&usage_path)?;
        let connection = Connection::open(&usage_path).db()?;
        configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory().db()?;
        configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    pub fn shrink_memory(&self) {
        if let Ok(conn) = self.connection.try_lock() {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }

    pub fn record_harness_quota(&self, record: &HarnessQuotaRecord) -> AppResult<()> {
        let harness_id = truncate_utf8(&record.harness_id, 128);
        if harness_id.is_empty() {
            return Ok(());
        }
        let plan = record
            .plan
            .as_deref()
            .map(|value| truncate_utf8(value, 128))
            .filter(|value| !value.is_empty());
        let remaining_credits = record
            .remaining_credits
            .filter(|value| value.is_finite() && *value >= 0.0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.execute(
            "INSERT INTO harness_quota_snapshots(harness_id, plan, limit_reached, remaining_credits, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(harness_id) DO UPDATE SET
               plan = COALESCE(excluded.plan, harness_quota_snapshots.plan),
               limit_reached = excluded.limit_reached,
               remaining_credits = COALESCE(excluded.remaining_credits, harness_quota_snapshots.remaining_credits),
               updated_at_ms = excluded.updated_at_ms",
            params![
                harness_id,
                plan,
                i64::from(record.limit_reached),
                remaining_credits,
                record.updated_at_ms.max(0)
            ],
        )
        .db()?;
        if !record.windows.is_empty() {
            tx.execute(
                "DELETE FROM harness_quota_windows WHERE harness_id = ?1",
                params![harness_id],
            )
            .db()?;
            for window in record.windows.iter().take(MAX_QUOTA_WINDOWS_PER_HARNESS) {
                if window.window_minutes <= 0 {
                    continue;
                }
                let label = window
                    .label
                    .as_deref()
                    .map(|value| truncate_utf8(value, 64))
                    .unwrap_or_default();
                tx.execute(
                    "INSERT INTO harness_quota_windows(
                       harness_id, window_minutes, label, used_percent, resets_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(harness_id, window_minutes, label) DO UPDATE SET
                       used_percent = excluded.used_percent,
                       resets_at_ms = COALESCE(excluded.resets_at_ms, harness_quota_windows.resets_at_ms),
                       updated_at_ms = excluded.updated_at_ms",
                    params![
                        harness_id,
                        window.window_minutes,
                        label,
                        clamp_percent(window.used_percent),
                        window.resets_at_ms.filter(|ts| *ts > 0),
                        record.updated_at_ms.max(0)
                    ],
                )
                .db()?;
            }
        }
        prune_quota_harnesses(&tx)?;
        tx.commit().db()?;
        Ok(())
    }

    /// Clears persisted quota snapshot and windows for a harness (e.g. after explicit sign-out or API billing).
    pub fn clear_harness_quota(&self, harness_id: &str) -> AppResult<()> {
        let harness_id = harness_id.trim();
        if harness_id.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.execute(
            "DELETE FROM harness_quota_windows WHERE harness_id = ?1",
            params![harness_id],
        )
        .db()?;
        tx.execute(
            "DELETE FROM harness_quota_snapshots WHERE harness_id = ?1",
            params![harness_id],
        )
        .db()?;
        tx.commit().db()?;
        Ok(())
    }

    /// Merges a single live quota window into SQLite without removing or re-stamping sibling windows.
    pub fn merge_quota_window(
        &self,
        harness_id: &str,
        plan: Option<&str>,
        limit_reached: bool,
        window: &QuotaWindowInput,
        updated_at_ms: i64,
    ) -> AppResult<()> {
        let harness_id = truncate_utf8(harness_id, 128);
        if harness_id.is_empty() || window.window_minutes <= 0 {
            return Ok(());
        }
        let plan = plan
            .map(|value| truncate_utf8(value, 128))
            .filter(|value| !value.is_empty());
        let ts = updated_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.execute(
            "INSERT INTO harness_quota_snapshots(harness_id, plan, limit_reached, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(harness_id) DO UPDATE SET
               plan = COALESCE(excluded.plan, harness_quota_snapshots.plan),
               limit_reached = excluded.limit_reached,
               updated_at_ms = excluded.updated_at_ms",
            params![harness_id, plan, i64::from(limit_reached), ts],
        )
        .db()?;
        let label = window
            .label
            .as_deref()
            .map(|value| truncate_utf8(value, 64))
            .unwrap_or_default();
        tx.execute(
            "INSERT INTO harness_quota_windows(
               harness_id, window_minutes, label, used_percent, resets_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(harness_id, window_minutes, label) DO UPDATE SET
               used_percent = excluded.used_percent,
               resets_at_ms = COALESCE(excluded.resets_at_ms, harness_quota_windows.resets_at_ms),
               updated_at_ms = excluded.updated_at_ms",
            params![
                harness_id,
                window.window_minutes,
                label,
                clamp_percent(window.used_percent),
                window.resets_at_ms.filter(|value| *value > 0),
                ts
            ],
        )
        .db()?;
        tx.execute(
            "DELETE FROM harness_quota_windows
             WHERE harness_id = ?1 AND rowid NOT IN (
               SELECT rowid FROM harness_quota_windows
               WHERE harness_id = ?1
               ORDER BY updated_at_ms DESC, window_minutes ASC, label ASC
               LIMIT ?2
             )",
            params![harness_id, MAX_QUOTA_WINDOWS_PER_HARNESS as i64],
        )
        .db()?;
        prune_quota_harnesses(&tx)?;
        tx.commit().db()?;
        Ok(())
    }

    pub fn record_turn_spend(&self, spend: &TurnSpendInput) -> AppResult<()> {
        let session_id = truncate_utf8(&spend.session_id, 256);
        let turn_id = truncate_utf8(&spend.turn_id, 256);
        let harness_id = truncate_utf8(&spend.harness_id, 128);
        if session_id.is_empty() || turn_id.is_empty() || harness_id.is_empty() {
            return Ok(());
        }
        let model_id = spend
            .model_id
            .as_deref()
            .map(|value| truncate_utf8(value, 256))
            .filter(|value| !value.is_empty());
        let provider_id = derive_provider_from_model(
            model_id.as_deref(),
            spend.provider_hint.as_deref(),
            Some(&harness_id),
        );
        let recorded_at_ms = spend.recorded_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.execute(
            "INSERT INTO provider_turn_spend(
               session_id, runtime_epoch, turn_id, harness_id, provider_id, model_id,
               input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
               cost_usd, recorded_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(session_id, runtime_epoch, turn_id) DO UPDATE SET
               harness_id = excluded.harness_id,
               provider_id = CASE
                 WHEN excluded.cost_usd > 0.0 OR provider_turn_spend.cost_usd <= 0.0
                   THEN excluded.provider_id
                 ELSE provider_turn_spend.provider_id
               END,
               model_id = COALESCE(excluded.model_id, provider_turn_spend.model_id),
               input_tokens = CASE
                 WHEN (excluded.cache_read_tokens > 0 OR excluded.cache_write_tokens > 0 OR excluded.cost_usd > 0.0)
                      AND provider_turn_spend.cache_read_tokens = 0
                      AND provider_turn_spend.cache_write_tokens = 0
                      AND provider_turn_spend.cost_usd <= 0.0
                   THEN excluded.input_tokens
                 WHEN (provider_turn_spend.cache_read_tokens > 0 OR provider_turn_spend.cache_write_tokens > 0 OR provider_turn_spend.cost_usd > 0.0)
                      AND excluded.cache_read_tokens = 0
                      AND excluded.cache_write_tokens = 0
                      AND excluded.cost_usd <= 0.0
                   THEN provider_turn_spend.input_tokens
                 ELSE MAX(provider_turn_spend.input_tokens, excluded.input_tokens)
               END,
               output_tokens = CASE
                 WHEN (excluded.cache_read_tokens > 0 OR excluded.cache_write_tokens > 0 OR excluded.cost_usd > 0.0)
                      AND provider_turn_spend.cache_read_tokens = 0
                      AND provider_turn_spend.cache_write_tokens = 0
                      AND provider_turn_spend.cost_usd <= 0.0
                   THEN excluded.output_tokens
                 WHEN (provider_turn_spend.cache_read_tokens > 0 OR provider_turn_spend.cache_write_tokens > 0 OR provider_turn_spend.cost_usd > 0.0)
                      AND excluded.cache_read_tokens = 0
                      AND excluded.cache_write_tokens = 0
                      AND excluded.cost_usd <= 0.0
                   THEN provider_turn_spend.output_tokens
                 ELSE MAX(provider_turn_spend.output_tokens, excluded.output_tokens)
               END,
               cache_read_tokens = MAX(provider_turn_spend.cache_read_tokens, excluded.cache_read_tokens),
               cache_write_tokens = MAX(provider_turn_spend.cache_write_tokens, excluded.cache_write_tokens),
               cost_usd = CASE
                 WHEN excluded.cost_usd > 0.0 THEN excluded.cost_usd
                 ELSE provider_turn_spend.cost_usd
               END,
               recorded_at_ms = MAX(provider_turn_spend.recorded_at_ms, excluded.recorded_at_ms)",
            params![
                session_id,
                spend.runtime_epoch.max(0),
                turn_id,
                harness_id,
                provider_id,
                model_id,
                spend.input_tokens.max(0),
                spend.output_tokens.max(0),
                spend.cache_read_tokens.max(0),
                spend.cache_write_tokens.max(0),
                sanitize_usd(spend.cost_usd),
                recorded_at_ms
            ],
        )
        .db()?;
        prune_spend_rows(&tx, recorded_at_ms)?;
        tx.commit().db()?;
        Ok(())
    }

    pub(crate) fn backfill_from_sage_connection(
        &self,
        sage_conn: &Connection,
        now_ms: i64,
    ) -> AppResult<usize> {
        {
            let existing: i64 = self
                .lock()
                .query_row("SELECT COUNT(*) FROM provider_turn_spend", [], |row| {
                    row.get(0)
                })
                .db()?;
            if existing > 0 {
                return Ok(0);
            }
        }
        let collected = queries::collect_backfill_inputs(sage_conn, now_ms)?;
        for spend in &collected {
            self.record_turn_spend(spend)?;
        }
        Ok(collected.len())
    }

    pub fn set_budget(&self, input: &SpendBudgetInput) -> AppResult<()> {
        let provider_id = normalize_provider_alias(&input.provider_id)
            .map(str::to_string)
            .unwrap_or_else(|| truncate_utf8(&input.provider_id.to_ascii_lowercase(), 64));
        if provider_id.is_empty() {
            return Ok(());
        }
        let daily_cap = sanitize_cap(input.daily_usd_cap);
        let weekly_cap = sanitize_cap(input.weekly_usd_cap);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        if daily_cap.is_none() && weekly_cap.is_none() {
            tx.execute(
                "DELETE FROM provider_spend_budgets WHERE provider_id = ?1",
                params![provider_id],
            )
            .db()?;
        } else {
            tx.execute(
                "INSERT INTO provider_spend_budgets(
                   provider_id, daily_usd_cap, weekly_usd_cap, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(provider_id) DO UPDATE SET
                   daily_usd_cap = excluded.daily_usd_cap,
                   weekly_usd_cap = excluded.weekly_usd_cap,
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    provider_id,
                    daily_cap,
                    weekly_cap,
                    input.updated_at_ms.max(0)
                ],
            )
            .db()?;
            tx.execute(
                "DELETE FROM provider_spend_budgets
                 WHERE provider_id NOT IN (
                   SELECT provider_id FROM provider_spend_budgets
                   ORDER BY updated_at_ms DESC, provider_id ASC
                   LIMIT ?1
                 )",
                params![MAX_SPEND_BUDGETS as i64],
            )
            .db()?;
        }
        tx.commit().db()?;
        Ok(())
    }

    pub fn query_summary(&self, now_ms: i64) -> AppResult<ProviderUsageSummary> {
        let conn = self.lock();
        queries::query_summary_in(&conn, now_ms)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
