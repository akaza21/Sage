use std::collections::HashMap;

use rusqlite::{Connection, Result, Row, params};
use sage_core::error::AppResult;

use crate::query::Query;

use super::types::{
    DAY_MS, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES, MAX_QUOTA_HARNESSES,
    MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, ProviderSpendSummary, ProviderUsageSummary,
    QuotaWindowInput, QuotaWindowSummary, SPEND_RETENTION_MS, SpendWindowTotals, TurnSpendInput,
    WEEK_MS, clamp_percent, non_empty_utf8, provider_display_label,
};

pub(super) struct QuotaSnapshot<'a> {
    pub(super) harness_id: &'a str,
    pub(super) plan: Option<&'a str>,
    pub(super) limit_reached: bool,
    pub(super) remaining_credits: Option<f64>,
    pub(super) updated_at_ms: i64,
}

impl QuotaSnapshot<'_> {
    pub(super) fn write(&self, tx: &Connection) -> AppResult<()> {
        tx.run(
            "INSERT INTO harness_quota_snapshots(harness_id, plan, limit_reached, remaining_credits, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(harness_id) DO UPDATE SET
               plan = COALESCE(excluded.plan, harness_quota_snapshots.plan),
               limit_reached = excluded.limit_reached,
               remaining_credits = COALESCE(excluded.remaining_credits, harness_quota_snapshots.remaining_credits),
               updated_at_ms = excluded.updated_at_ms",
            params![
                self.harness_id,
                non_empty_utf8(self.plan, 128),
                self.limit_reached,
                self.remaining_credits
                    .filter(|credits| credits.is_finite() && *credits >= 0.0),
                self.updated_at_ms
            ],
        )?;
        Ok(())
    }
}

pub(super) fn write_quota_window(
    tx: &Connection,
    harness_id: &str,
    window: &QuotaWindowInput,
    updated_at_ms: i64,
) -> AppResult<()> {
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
            non_empty_utf8(window.label.as_deref(), 64).unwrap_or_default(),
            clamp_percent(window.used_percent),
            window.resets_at_ms.filter(|at| *at > 0),
            updated_at_ms
        ],
    )?;
    Ok(())
}

pub(super) fn prune_quota_harnesses(tx: &Connection) -> AppResult<()> {
    tx.run(
        "DELETE FROM harness_quota_snapshots
         WHERE harness_id NOT IN (
           SELECT harness_id FROM harness_quota_snapshots
           ORDER BY updated_at_ms DESC, harness_id ASC
           LIMIT ?1
         )",
        params![MAX_QUOTA_HARNESSES as i64],
    )?;
    Ok(())
}

pub(super) fn prune_spend_rows(tx: &Connection, now_ms: i64) -> AppResult<()> {
    tx.run(
        "DELETE FROM provider_turn_spend WHERE recorded_at_ms < ?1",
        params![now_ms.saturating_sub(SPEND_RETENTION_MS)],
    )?;
    Ok(())
}

pub(super) fn query_summary_in(conn: &Connection, now_ms: i64) -> AppResult<ProviderUsageSummary> {
    Ok(ProviderUsageSummary {
        quotas: load_quotas(conn)?,
        providers: load_provider_spend(conn, now_ms)?,
        updated_at_ms: now_ms.max(0),
    })
}

pub(super) fn collect_backfill_inputs(
    sage_conn: &Connection,
    now_ms: i64,
) -> AppResult<Vec<TurnSpendInput>> {
    let has_table: bool = sage_conn.one(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type = 'table' AND name = 'acp_turn_usage_snapshots')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let cutoff = now_ms.saturating_sub(WEEK_MS);
    sage_conn.rows(
        "SELECT u.session_id, u.runtime_epoch, u.turn_id, s.binding_id, s.model_id,
                    u.input_tokens, u.output_tokens, u.updated_at
             FROM acp_turn_usage_snapshots u
             JOIN agent_sessions s ON s.id = u.session_id
             WHERE u.updated_at >= ?1
             ORDER BY u.updated_at DESC
             LIMIT ?2",
        params![cutoff, MAX_BACKFILL_ROWS as i64],
        |row| {
            Ok(TurnSpendInput {
                session_id: row.get(0)?,
                runtime_epoch: row.get(1)?,
                turn_id: row.get(2)?,
                harness_id: row.get(3)?,
                provider_hint: None,
                model_id: row.get(4)?,
                input_tokens: row.get(5)?,
                output_tokens: row.get(6)?,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: 0.0,
                recorded_at_ms: row.get(7)?,
            })
        },
    )
}

fn load_quotas(conn: &Connection) -> AppResult<Vec<HarnessQuotaSummary>> {
    let mut quotas = conn.rows(
        "SELECT harness_id, plan, limit_reached, remaining_credits, updated_at_ms
         FROM harness_quota_snapshots
         ORDER BY updated_at_ms DESC, harness_id ASC
         LIMIT ?1",
        params![MAX_QUOTA_HARNESSES as i64],
        |row| {
            Ok(HarnessQuotaSummary {
                harness_id: row.get(0)?,
                plan: row.get(1)?,
                limit_reached: row.get(2)?,
                remaining_credits: row.get(3)?,
                updated_at_ms: row.get(4)?,
                windows: Vec::new(),
            })
        },
    )?;
    for quota in &mut quotas {
        quota.windows = conn.rows(
            "SELECT label, window_minutes, used_percent, resets_at_ms, updated_at_ms
             FROM harness_quota_windows
             WHERE harness_id = ?1
             ORDER BY CASE WHEN label = '' THEN 0 ELSE 1 END, window_minutes ASC, label ASC
             LIMIT ?2",
            params![quota.harness_id, MAX_QUOTA_WINDOWS_PER_HARNESS as i64],
            |row| {
                Ok(QuotaWindowSummary {
                    label: Some(row.get(0)?).filter(|label: &String| !label.is_empty()),
                    window_minutes: row.get(1)?,
                    used_percent: row.get(2)?,
                    resets_at_ms: row.get(3)?,
                    updated_at_ms: row.get(4)?,
                })
            },
        )?;
    }
    Ok(quotas)
}

fn spend_totals(row: &Row<'_>, first: usize) -> Result<SpendWindowTotals> {
    let [
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
    ]: [i64; 4] = [
        row.get(first)?,
        row.get(first + 1)?,
        row.get(first + 2)?,
        row.get(first + 3)?,
    ];
    Ok(SpendWindowTotals {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        total_tokens: input_tokens
            .saturating_add(output_tokens)
            .saturating_add(cache_read_tokens)
            .saturating_add(cache_write_tokens),
        cost_usd: row.get(first + 4)?,
        turn_count: row.get(first + 5)?,
    })
}

fn load_provider_spend(conn: &Connection, now_ms: i64) -> AppResult<Vec<ProviderSpendSummary>> {
    let day_cutoff = now_ms.saturating_sub(DAY_MS);
    let week_cutoff = now_ms.saturating_sub(WEEK_MS);
    let budgets: HashMap<String, (Option<f64>, Option<f64>)> = conn
        .rows(
            "SELECT provider_id, daily_usd_cap, weekly_usd_cap
             FROM provider_spend_budgets
             LIMIT ?1",
            params![MAX_SPEND_BUDGETS as i64],
            |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))),
        )?
        .into_iter()
        .collect();
    let used_harnesses: Vec<(String, String)> = conn.rows(
        "SELECT DISTINCT provider_id, harness_id
         FROM provider_turn_spend
         WHERE recorded_at_ms >= ?1
         ORDER BY provider_id ASC, harness_id ASC",
        params![week_cutoff],
        |row| row.try_into(),
    )?;
    let mut harnesses: HashMap<String, Vec<String>> = HashMap::new();
    for (provider_id, harness_id) in used_harnesses {
        harnesses.entry(provider_id).or_default().push(harness_id);
    }
    conn.rows(
        "SELECT
           provider_id,
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN input_tokens ELSE 0 END), 0),
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN output_tokens ELSE 0 END), 0),
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN cache_read_tokens ELSE 0 END), 0),
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN cache_write_tokens ELSE 0 END), 0),
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN cost_usd ELSE 0.0 END), 0.0),
           COALESCE(SUM(CASE WHEN recorded_at_ms >= ?2 THEN 1 ELSE 0 END), 0),
           COALESCE(SUM(input_tokens), 0),
           COALESCE(SUM(output_tokens), 0),
           COALESCE(SUM(cache_read_tokens), 0),
           COALESCE(SUM(cache_write_tokens), 0),
           COALESCE(SUM(cost_usd), 0.0),
           COUNT(*),
           MAX(recorded_at_ms)
         FROM provider_turn_spend
         WHERE recorded_at_ms >= ?1
         GROUP BY provider_id
         ORDER BY
           COALESCE(SUM(cost_usd), 0.0) DESC,
           COALESCE(SUM(input_tokens + output_tokens + cache_read_tokens + cache_write_tokens), 0) DESC,
           provider_id ASC
         LIMIT ?3",
        params![week_cutoff, day_cutoff, MAX_PROVIDER_SUMMARIES as i64],
        |row| {
            let provider_id: String = row.get(0)?;
            let (daily_usd_cap, weekly_usd_cap) =
                budgets.get(&provider_id).copied().unwrap_or_default();
            Ok(ProviderSpendSummary {
                label: provider_display_label(&provider_id),
                harnesses: harnesses.remove(&provider_id).unwrap_or_default(),
                provider_id,
                day: spend_totals(row, 1)?,
                week: spend_totals(row, 7)?,
                daily_usd_cap,
                weekly_usd_cap,
                last_recorded_at_ms: row.get(13)?,
            })
        },
    )
}
