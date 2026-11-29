use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;

use crate::{error::SqliteResultExt, files::reject_path_alias};

use super::types::{
    DAY_MS, HarnessQuotaSummary, MAX_BACKFILL_ROWS, MAX_PROVIDER_SUMMARIES, MAX_QUOTA_HARNESSES,
    MAX_QUOTA_WINDOWS_PER_HARNESS, MAX_SPEND_BUDGETS, MAX_SPEND_ROWS, ProviderSpendSummary,
    ProviderUsageSummary, QuotaWindowSummary, SPEND_RETENTION_MS, SpendWindowTotals,
    TurnSpendInput, WEEK_MS, provider_display_label,
};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS harness_quota_snapshots (
  harness_id TEXT PRIMARY KEY,
  plan TEXT,
  limit_reached INTEGER NOT NULL DEFAULT 0,
  updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS harness_quota_windows (
  harness_id TEXT NOT NULL,
  window_minutes INTEGER NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  used_percent REAL NOT NULL,
  resets_at_ms INTEGER,
  updated_at_ms INTEGER NOT NULL,
  PRIMARY KEY (harness_id, window_minutes, label),
  FOREIGN KEY (harness_id) REFERENCES harness_quota_snapshots(harness_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE IF NOT EXISTS provider_turn_spend (
  session_id TEXT NOT NULL,
  runtime_epoch INTEGER NOT NULL DEFAULT 0,
  turn_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  provider_id TEXT NOT NULL,
  model_id TEXT,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL NOT NULL DEFAULT 0.0,
  recorded_at_ms INTEGER NOT NULL,
  PRIMARY KEY (session_id, runtime_epoch, turn_id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_provider_turn_spend_recorded_at
  ON provider_turn_spend(recorded_at_ms DESC);

CREATE TABLE IF NOT EXISTS provider_spend_budgets (
  provider_id TEXT PRIMARY KEY,
  daily_usd_cap REAL,
  weekly_usd_cap REAL,
  updated_at_ms INTEGER NOT NULL
) STRICT;
"#;

pub(super) fn reject_sidecar_aliases(usage_path: &Path) -> AppResult<()> {
    reject_path_alias(usage_path)?;
    if let Some(name) = usage_path.file_name().and_then(|value| value.to_str()) {
        for suffix in ["-wal", "-shm"] {
            reject_path_alias(&usage_path.with_file_name(format!("{name}{suffix}")))?;
        }
    }
    Ok(())
}

pub(super) fn configure_connection(connection: &Connection) -> AppResult<()> {
    connection.pragma_update(None, "journal_mode", "WAL").db()?;
    connection.pragma_update(None, "foreign_keys", "ON").db()?;
    connection.pragma_update(None, "busy_timeout", 5_000).db()?;
    connection
        .pragma_update(None, "wal_autocheckpoint", 256)
        .db()?;
    connection
        .pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)
        .db()?;
    connection.execute_batch(SCHEMA_SQL).db()?;
    migrate_quota_window_labels(connection)?;
    Ok(())
}

fn migrate_quota_window_labels(connection: &Connection) -> AppResult<()> {
    let mut stmt = connection
        .prepare("PRAGMA table_info(harness_quota_windows)")
        .db()?;
    let has_label = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .db()?
        .filter_map(Result::ok)
        .any(|col| col == "label");
    drop(stmt);
    if has_label {
        return Ok(());
    }
    connection
        .execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE harness_quota_windows_v2 (
               harness_id TEXT NOT NULL,
               window_minutes INTEGER NOT NULL,
               label TEXT NOT NULL DEFAULT '',
               used_percent REAL NOT NULL,
               resets_at_ms INTEGER,
               updated_at_ms INTEGER NOT NULL,
               PRIMARY KEY (harness_id, window_minutes, label),
               FOREIGN KEY (harness_id) REFERENCES harness_quota_snapshots(harness_id) ON DELETE CASCADE
             ) STRICT;
             INSERT INTO harness_quota_windows_v2(
               harness_id, window_minutes, label, used_percent, resets_at_ms, updated_at_ms
             )
             SELECT harness_id, window_minutes, '', used_percent, resets_at_ms, updated_at_ms
             FROM harness_quota_windows;
             DROP TABLE harness_quota_windows;
             ALTER TABLE harness_quota_windows_v2 RENAME TO harness_quota_windows;
             COMMIT;",
        )
        .db()?;
    Ok(())
}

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
    tx.execute(
        "DELETE FROM provider_turn_spend
         WHERE rowid NOT IN (
           SELECT rowid FROM provider_turn_spend
           ORDER BY recorded_at_ms DESC, rowid DESC
           LIMIT ?1
         )",
        params![MAX_SPEND_ROWS as i64],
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
            "SELECT harness_id, plan, limit_reached, updated_at_ms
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
                row.get::<_, i64>(3)?,
            ))
        })
        .db()?;
    let mut out = Vec::new();
    for snapshot in snapshot_rows {
        let (harness_id, plan, limit_reached, updated_at_ms) = snapshot.db()?;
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
            updated_at_ms,
            windows,
        });
    }
    Ok(out)
}

struct ProviderAccumulator {
    harnesses: BTreeSet<String>,
    day: SpendWindowTotals,
    week: SpendWindowTotals,
    last_recorded_at_ms: i64,
}

fn add_spend_totals(
    totals: &mut SpendWindowTotals,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    cost_usd: f64,
) {
    totals.input_tokens = totals.input_tokens.saturating_add(input);
    totals.output_tokens = totals.output_tokens.saturating_add(output);
    totals.cache_read_tokens = totals.cache_read_tokens.saturating_add(cache_read);
    totals.cache_write_tokens = totals.cache_write_tokens.saturating_add(cache_write);
    totals.total_tokens = totals
        .total_tokens
        .saturating_add(input)
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    totals.cost_usd += cost_usd;
    totals.turn_count = totals.turn_count.saturating_add(1);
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

    let mut stmt = conn
        .prepare(
            "SELECT provider_id, harness_id, input_tokens, output_tokens,
                    cache_read_tokens, cache_write_tokens, cost_usd, recorded_at_ms
             FROM provider_turn_spend
             WHERE recorded_at_ms >= ?1
             ORDER BY recorded_at_ms DESC
             LIMIT ?2",
        )
        .db()?;
    let rows = stmt
        .query_map(params![week_cutoff, MAX_SPEND_ROWS as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, f64>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })
        .db()?;

    let mut map: BTreeMap<String, ProviderAccumulator> = BTreeMap::new();
    for row in rows {
        let (provider_id, harness_id, input, output, cr, cw, cost, recorded_at_ms) = row.db()?;
        let entry = map
            .entry(provider_id)
            .or_insert_with(|| ProviderAccumulator {
                harnesses: BTreeSet::new(),
                day: SpendWindowTotals::default(),
                week: SpendWindowTotals::default(),
                last_recorded_at_ms: recorded_at_ms,
            });
        entry.harnesses.insert(harness_id);
        entry.last_recorded_at_ms = entry.last_recorded_at_ms.max(recorded_at_ms);
        add_spend_totals(&mut entry.week, input, output, cr, cw, cost);
        if recorded_at_ms >= day_cutoff {
            add_spend_totals(&mut entry.day, input, output, cr, cw, cost);
        }
    }

    let mut summaries: Vec<ProviderSpendSummary> = map
        .into_iter()
        .map(|(provider_id, acc)| {
            let (daily_usd_cap, weekly_usd_cap) =
                budgets.get(&provider_id).copied().unwrap_or((None, None));
            ProviderSpendSummary {
                label: provider_display_label(&provider_id),
                provider_id,
                harnesses: acc.harnesses.into_iter().collect(),
                day: acc.day,
                week: acc.week,
                daily_usd_cap,
                weekly_usd_cap,
                last_recorded_at_ms: acc.last_recorded_at_ms,
            }
        })
        .collect();
    summaries.sort_by(|left, right| {
        right
            .week
            .cost_usd
            .total_cmp(&left.week.cost_usd)
            .then_with(|| right.week.total_tokens.cmp(&left.week.total_tokens))
            .then_with(|| left.provider_id.cmp(&right.provider_id))
    });
    summaries.truncate(MAX_PROVIDER_SUMMARIES);
    Ok(summaries)
}
