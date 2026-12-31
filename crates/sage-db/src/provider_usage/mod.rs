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

use crate::error::SqliteResultExt;
use crate::query::Query;

use queries::prune_quota_harnesses;
use schema::{configure_connection, reject_sidecar_aliases};

pub use types::{
    DAY_MS, HarnessQuotaRecord, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES,
    MAX_QUOTA_HARNESSES, MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, ProviderSpendSummary,
    ProviderUsageSummary, QuotaWindowInput, QuotaWindowSummary, SPEND_RETENTION_MS,
    SpendBudgetInput, SpendWindowTotals, TurnSpendInput, WEEK_MS, derive_provider_from_model,
    provider_display_label,
};

use types::{clamp_percent, normalize_provider_alias, sanitize_cap, truncate_utf8};

#[derive(Debug, Clone)]
pub struct ProviderUsageStore {
    connection: Arc<Mutex<Connection>>,
    is_disk: bool,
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
            is_disk: true,
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory().db()?;
        configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            is_disk: false,
        })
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
        tx.run(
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
        )?;
        if !record.windows.is_empty() {
            tx.run(
                "DELETE FROM harness_quota_windows WHERE harness_id = ?1",
                params![harness_id],
            )?;
            for window in record.windows.iter().take(MAX_QUOTA_WINDOWS_PER_HARNESS) {
                if window.window_minutes <= 0 {
                    continue;
                }
                let label = window
                    .label
                    .as_deref()
                    .map(|value| truncate_utf8(value, 64))
                    .unwrap_or_default();
                tx.run(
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
                )?;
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
        let plan = plan
            .map(|value| truncate_utf8(value, 128))
            .filter(|value| !value.is_empty());
        let ts = updated_at_ms.max(0);
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        tx.run(
            "INSERT INTO harness_quota_snapshots(harness_id, plan, limit_reached, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(harness_id) DO UPDATE SET
               plan = COALESCE(excluded.plan, harness_quota_snapshots.plan),
               limit_reached = excluded.limit_reached,
               updated_at_ms = excluded.updated_at_ms",
            params![harness_id, plan, i64::from(limit_reached), ts],
        )?;
        let label = window
            .label
            .as_deref()
            .map(|value| truncate_utf8(value, 64))
            .unwrap_or_default();
        tx.run(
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
        )?;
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
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        queries::record_turn_spend_in_tx(&tx, spend)?;
        tx.commit().db()
    }

    pub(crate) fn has_recorded_spend(&self) -> AppResult<bool> {
        let existing: i64 =
            self.lock()
                .one("SELECT COUNT(*) FROM provider_turn_spend", [], |row| {
                    row.get(0)
                })?;
        Ok(existing > 0)
    }

    pub(crate) fn collect_backfill_inputs_from(
        sage_conn: &Connection,
        now_ms: i64,
    ) -> AppResult<Vec<TurnSpendInput>> {
        queries::collect_backfill_inputs(sage_conn, now_ms)
    }

    pub(crate) fn apply_backfill_inputs(&self, collected: &[TurnSpendInput]) -> AppResult<usize> {
        if collected.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        for spend in collected {
            queries::record_turn_spend_in_tx(&tx, spend)?;
        }
        tx.commit().db()?;
        Ok(collected.len())
    }

    #[cfg(test)]
    pub(crate) fn backfill_from_sage_connection(
        &self,
        sage_conn: &Connection,
        now_ms: i64,
    ) -> AppResult<usize> {
        if self.has_recorded_spend()? {
            return Ok(0);
        }
        let collected = Self::collect_backfill_inputs_from(sage_conn, now_ms)?;
        self.apply_backfill_inputs(&collected)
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
        let conn = self.lock();
        queries::query_summary_in(&conn, now_ms)
    }

    /// Checkpoints and truncates `provider-usage.db`'s WAL and switches to
    /// DELETE mode for clean shutdown. Returns `true` when checkpoint was not busy.
    pub fn checkpoint_and_close(&self) -> bool {
        if !self.is_disk {
            return true;
        }
        let conn = self.lock();
        let busy = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|flag| flag != 0)
            .unwrap_or(true);
        let _ = conn.pragma_update(None, "journal_mode", "DELETE");
        !busy
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        lock(&self.connection)
    }
}
