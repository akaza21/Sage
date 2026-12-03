use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;

use super::types::{
    DAY_MS, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES, MAX_QUOTA_HARNESSES,
    MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, ProviderSpendSummary, ProviderUsageSummary,
    QuotaWindowSummary, SPEND_RETENTION_MS, SpendWindowTotals, TurnSpendInput, WEEK_MS,
    provider_display_label,
};

pub(super) fn prune_quota_harnesses(tx: &Connection) -> AppResult<()> {
    tx.execute(
        "DELETE FROM harness_quota_snapshots
         WHERE harness_id NOT IN (
           SELECT harness_id FROM harness_quota_snapshots
           ORDER BY updated_at_ms DESC, harness_id ASC
           LIMIT ?1
         )",
        params![MAX_QUOTA_HARNESSES as i64],
    )
    .db()?;
    Ok(())
}

pub(super) fn prune_spend_rows(tx: &Connection, now_ms: i64) -> AppResult<()> {
    let min_keep_ms = now_ms.saturating_sub(SPEND_RETENTION_MS);
    tx.execute(
        "DELETE FROM provider_turn_spend WHERE recorded_at_ms < ?1",
        params![min_keep_ms],
    )
    .db()?;
    Ok(())
}

pub(super) fn query_summary_in(conn: &Connection, now_ms: i64) -> AppResult<ProviderUsageSummary> {
    let quotas = load_quotas(conn)?;
    let providers = load_provider_spend(conn, now_ms)?;
    Ok(ProviderUsageSummary {
        quotas,
        providers,
        updated_at_ms: now_ms.max(0),
    })
}

pub(super) fn collect_backfill_inputs(
    sage_conn: &Connection,
    now_ms: i64,
) -> AppResult<Vec<TurnSpendInput>> {
    let has_tables: Option<i64> = sage_conn
        .query_row(
            "SELECT 1 FROM sqlite_schema
             WHERE type = 'table' AND name = 'acp_turn_usage_snapshots'",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    if has_tables.is_none() {
        return Ok(Vec::new());
    }
    let cutoff = now_ms.saturating_sub(WEEK_MS);
    let mut stmt = sage_conn
        .prepare(
            "SELECT u.session_id, u.runtime_epoch, u.turn_id, s.binding_id, s.model_id,
                    u.input_tokens, u.output_tokens, u.updated_at
             FROM acp_turn_usage_snapshots u
             JOIN agent_sessions s ON s.id = u.session_id
             WHERE u.updated_at >= ?1
             ORDER BY u.updated_at DESC
             LIMIT ?2",
        )
        .db()?;
    let rows = stmt
        .query_map(params![cutoff, MAX_BACKFILL_ROWS as i64], |row| {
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
        })
        .db()?;
    let mut collected = Vec::new();
    for item in rows {
        collected.push(item.db()?);
    }
    Ok(collected)
}

fn load_quotas(conn: &Connection) -> AppResult<Vec<HarnessQuotaSummary>> {
    let mut stmt = conn
        .prepare(
            "SELECT harness_id, plan, limit_reached, remaining_credits, updated_at_ms
             FROM harness_quota_snapshots
             ORDER BY updated_at_ms DESC, harness_id ASC
             LIMIT ?1",
        )
        .db()?;
    let mut win_stmt = conn
        .prepare(
            "SELECT label, window_minutes, used_percent, resets_at_ms, updated_at_ms
             FROM harness_quota_windows
             WHERE harness_id = ?1
             ORDER BY CASE WHEN label = '' THEN 0 ELSE 1 END, window_minutes ASC, label ASC
             LIMIT ?2",
        )
        .db()?;
    let snapshot_rows = stmt
        .query_map(params![MAX_QUOTA_HARNESSES as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, Option<f64>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .db()?;
    let mut out = Vec::new();
    for snapshot in snapshot_rows {
        let (harness_id, plan, limit_reached, remaining_credits, updated_at_ms) = snapshot.db()?;
        let win_rows = win_stmt
            .query_map(
                params![&harness_id, MAX_QUOTA_WINDOWS_PER_HARNESS as i64],
                |row| {
                    let raw_label: String = row.get(0)?;
                    Ok(QuotaWindowSummary {
                        label: (!raw_label.is_empty()).then_some(raw_label),
                        window_minutes: row.get(1)?,
                        used_percent: row.get(2)?,
                        resets_at_ms: row.get(3)?,
                        updated_at_ms: row.get(4)?,
                    })
                },
            )
            .db()?;
        let mut windows = Vec::new();
        for win in win_rows {
            windows.push(win.db()?);
        }
        out.push(HarnessQuotaSummary {
            harness_id,
            plan,
            limit_reached,
            remaining_credits,
            updated_at_ms,
            windows,
        });
    }
    Ok(out)
}

fn spend_totals(
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    cost_usd: f64,
    turn_count: i64,
) -> SpendWindowTotals {
    let total_tokens = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens);
    SpendWindowTotals {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        total_tokens,
        cost_usd,
        turn_count,
    }
}

fn load_provider_spend(conn: &Connection, now_ms: i64) -> AppResult<Vec<ProviderSpendSummary>> {
    let day_cutoff = now_ms.saturating_sub(DAY_MS);
    let week_cutoff = now_ms.saturating_sub(WEEK_MS);
    let mut budgets: BTreeMap<String, (Option<f64>, Option<f64>)> = BTreeMap::new();
    let mut budget_stmt = conn
        .prepare(
            "SELECT provider_id, daily_usd_cap, weekly_usd_cap
             FROM provider_spend_budgets
             LIMIT ?1",
        )
        .db()?;
    let budget_rows = budget_stmt
        .query_map(params![MAX_SPEND_BUDGETS as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<f64>>(1)?,
                row.get::<_, Option<f64>>(2)?,
            ))
        })
        .db()?;
    for item in budget_rows {
        let (provider_id, daily, weekly) = item.db()?;
        budgets.insert(provider_id, (daily, weekly));
    }

    let mut harnesses_by_provider: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut harness_stmt = conn
        .prepare(
            "SELECT DISTINCT provider_id, harness_id
             FROM provider_turn_spend
             WHERE recorded_at_ms >= ?1
             ORDER BY provider_id ASC, harness_id ASC",
        )
        .db()?;
    let harness_rows = harness_stmt
        .query_map(params![week_cutoff], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .db()?;
    for item in harness_rows {
        let (provider_id, harness_id) = item.db()?;
        harnesses_by_provider
            .entry(provider_id)
            .or_default()
            .push(harness_id);
    }

    let mut stmt = conn
        .prepare(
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
        )
        .db()?;
    let rows = stmt
        .query_map(
            params![week_cutoff, day_cutoff, MAX_PROVIDER_SUMMARIES as i64],
            |row| {
                let provider_id: String = row.get(0)?;
                let day = spend_totals(
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                );
                let week = spend_totals(
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                );
                let last_recorded_at_ms: i64 = row.get(13)?;
                Ok((provider_id, day, week, last_recorded_at_ms))
            },
        )
        .db()?;

    let mut summaries = Vec::new();
    for item in rows {
        let (provider_id, day, week, last_recorded_at_ms) = item.db()?;
        let (daily_usd_cap, weekly_usd_cap) =
            budgets.get(&provider_id).copied().unwrap_or((None, None));
        let harnesses = harnesses_by_provider
            .remove(&provider_id)
            .unwrap_or_default();
        summaries.push(ProviderSpendSummary {
            label: provider_display_label(&provider_id),
            provider_id,
            harnesses,
            day,
            week,
            daily_usd_cap,
            weekly_usd_cap,
            last_recorded_at_ms,
        });
    }
    Ok(summaries)
}
