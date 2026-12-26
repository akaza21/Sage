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
use sage_core::sync::lock;

use crate::connections::open_private;
use crate::error::SqliteResultExt;
use crate::query::Query;

use queries::{QuotaSnapshot, prune_quota_harnesses, prune_spend_rows, write_quota_window};
use schema::configure_connection;

pub use types::{
    DAY_MS, HarnessQuotaRecord, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES,
    MAX_QUOTA_HARNESSES, MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, ProviderSpendSummary,
    ProviderUsageSummary, QuotaWindowInput, QuotaWindowSummary, SPEND_RETENTION_MS,
    SpendBudgetInput, SpendWindowTotals, TurnSpendInput, WEEK_MS, derive_provider_from_model,
    provider_display_label,
};

use types::{non_empty_utf8, normalize_provider_alias, sanitize_cap, sanitize_usd, truncate_utf8};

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
        Self::with_connection(open_private(profile_dir, "provider-usage.db")?)
    }

    pub fn open_in_memory() -> AppResult<Self> {
        Self::with_connection(Connection::open_in_memory().db()?)
    }

    fn with_connection(connection: Connection) -> AppResult<Self> {
        configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    pub fn record_harness_quota(&self, record: &HarnessQuotaRecord) -> AppResult<()> {
        let harness_id = truncate_utf8(&record.harness_id, 128);
        if harness_id.is_empty() {
            return Ok(());
        }
        let updated_at_ms = record.updated_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        QuotaSnapshot {
            harness_id: &harness_id,
            plan: record.plan.as_deref(),
            limit_reached: record.limit_reached,
            remaining_credits: record.remaining_credits,
            updated_at_ms,
        }
        .write(&tx)?;
        if !record.windows.is_empty() {
            tx.run(
                "DELETE FROM harness_quota_windows WHERE harness_id = ?1",
                params![harness_id],
            )?;
            for window in record.windows.iter().take(MAX_QUOTA_WINDOWS_PER_HARNESS) {
                if window.window_minutes > 0 {
                    write_quota_window(&tx, &harness_id, window, updated_at_ms)?;
                }
            }
        }
        prune_quota_harnesses(&tx)?;
        tx.commit().db()
    }

    /// Clears persisted quota snapshot and windows for a harness (e.g. after explicit sign-out or API billing).
    pub fn clear_harness_quota(&self, harness_id: &str) -> AppResult<()> {
        let harness_id = harness_id.trim();
        if harness_id.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.run(
            "DELETE FROM harness_quota_windows WHERE harness_id = ?1",
            params![harness_id],
        )?;
        tx.run(
            "DELETE FROM harness_quota_snapshots WHERE harness_id = ?1",
            params![harness_id],
        )?;
        tx.commit().db()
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
        let updated_at_ms = updated_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        QuotaSnapshot {
            harness_id: &harness_id,
            plan,
            limit_reached,
            remaining_credits: None,
            updated_at_ms,
        }
        .write(&tx)?;
        write_quota_window(&tx, &harness_id, window, updated_at_ms)?;
        tx.run(
            "DELETE FROM harness_quota_windows
             WHERE harness_id = ?1 AND rowid NOT IN (
               SELECT rowid FROM harness_quota_windows
               WHERE harness_id = ?1
               ORDER BY updated_at_ms DESC, window_minutes ASC, label ASC
               LIMIT ?2
             )",
            params![harness_id, MAX_QUOTA_WINDOWS_PER_HARNESS as i64],
        )?;
        prune_quota_harnesses(&tx)?;
        tx.commit().db()
    }

    pub fn record_turn_spend(&self, spend: &TurnSpendInput) -> AppResult<()> {
        let session_id = truncate_utf8(&spend.session_id, 256);
        let turn_id = truncate_utf8(&spend.turn_id, 256);
        let harness_id = truncate_utf8(&spend.harness_id, 128);
        if session_id.is_empty() || turn_id.is_empty() || harness_id.is_empty() {
            return Ok(());
        }
        let model_id = non_empty_utf8(spend.model_id.as_deref(), 256);
        let provider_id = derive_provider_from_model(
            model_id.as_deref(),
            spend.provider_hint.as_deref(),
            Some(&harness_id),
        );
        let recorded_at_ms = spend.recorded_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        let [input_tokens, output_tokens] = ["input_tokens", "output_tokens"].map(merged_tokens);
        tx.run(
            &format!(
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
               {input_tokens},
               {output_tokens},
               cache_read_tokens = MAX(provider_turn_spend.cache_read_tokens, excluded.cache_read_tokens),
               cache_write_tokens = MAX(provider_turn_spend.cache_write_tokens, excluded.cache_write_tokens),
               cost_usd = CASE
                 WHEN excluded.cost_usd > 0.0 THEN excluded.cost_usd
                 ELSE provider_turn_spend.cost_usd
               END,
               recorded_at_ms = MAX(provider_turn_spend.recorded_at_ms, excluded.recorded_at_ms)"),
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
        )?;
        prune_spend_rows(&tx, recorded_at_ms)?;
        tx.commit().db()
    }

    pub(crate) fn backfill_from_sage_connection(
        &self,
        sage_conn: &Connection,
        now_ms: i64,
    ) -> AppResult<usize> {
        let recorded: bool = self.lock().one(
            "SELECT EXISTS(SELECT 1 FROM provider_turn_spend)",
            [],
            |row| row.get(0),
        )?;
        if recorded {
            return Ok(0);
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
            tx.run(
                "DELETE FROM provider_spend_budgets WHERE provider_id = ?1",
                params![provider_id],
            )?;
        } else {
            tx.run(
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
            )?;
            tx.run(
                "DELETE FROM provider_spend_budgets
                 WHERE provider_id NOT IN (
                   SELECT provider_id FROM provider_spend_budgets
                   ORDER BY updated_at_ms DESC, provider_id ASC
                   LIMIT ?1
                 )",
                params![MAX_SPEND_BUDGETS as i64],
            )?;
        }
        tx.commit().db()
    }

    pub fn query_summary(&self, now_ms: i64) -> AppResult<ProviderUsageSummary> {
        queries::query_summary_in(&self.lock(), now_ms)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        lock(&self.connection)
    }
}

/// A report with cache or cost figures replaces one without them; two of a
/// kind keep the larger count.
fn merged_tokens(column: &str) -> String {
    format!(
        "{column} = CASE
        WHEN (excluded.cache_read_tokens > 0 OR excluded.cache_write_tokens > 0 OR excluded.cost_usd > 0.0)
             AND provider_turn_spend.cache_read_tokens = 0
             AND provider_turn_spend.cache_write_tokens = 0
             AND provider_turn_spend.cost_usd <= 0.0
          THEN excluded.{column}
        WHEN (provider_turn_spend.cache_read_tokens > 0 OR provider_turn_spend.cache_write_tokens > 0 OR provider_turn_spend.cost_usd > 0.0)
             AND excluded.cache_read_tokens = 0
             AND excluded.cache_write_tokens = 0
             AND excluded.cost_usd <= 0.0
          THEN provider_turn_spend.{column}
        ELSE MAX(provider_turn_spend.{column}, excluded.{column})
      END"
    )
}
