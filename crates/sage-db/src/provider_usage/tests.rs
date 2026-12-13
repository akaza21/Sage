use super::*;
use rusqlite::Connection;

#[test]
fn derives_provider_from_model_prefix_and_families() {
    assert_eq!(
        derive_provider_from_model(Some("claude-sonnet-4-5"), None, Some("pi")),
        "anthropic"
    );
    assert_eq!(
        derive_provider_from_model(
            Some("openrouter/anthropic/claude-3.7-sonnet"),
            None,
            Some("pi")
        ),
        "openrouter"
    );
    assert_eq!(
        derive_provider_from_model(Some("gpt-5.1-codex"), None, Some("codex")),
        "openai"
    );
    assert_eq!(
        derive_provider_from_model(Some("o3-mini"), None, Some("pi")),
        "openai"
    );
    assert_eq!(
        derive_provider_from_model(Some("gemini-2.5-pro"), None, Some("opencode")),
        "google"
    );
    assert_eq!(
        derive_provider_from_model(
            Some("google-gemini-cli/gemini-2.5-flash"),
            Some("google-gemini-cli"),
            Some("pi")
        ),
        "google"
    );
    assert_eq!(
        derive_provider_from_model(Some("xai/grok-4"), None, Some("opencode")),
        "xai"
    );
    assert_eq!(
        derive_provider_from_model(Some("deepseek-chat"), None, Some("pi")),
        "deepseek"
    );
    assert_eq!(
        derive_provider_from_model(None, Some("openai-codex"), Some("pi")),
        "openai"
    );
    assert_eq!(
        derive_provider_from_model(Some("custom-local-model"), None, Some("claude-code-sdk")),
        "anthropic"
    );
}

#[test]
fn quota_snapshot_and_single_window_merge_preserve_siblings() {
    let store = ProviderUsageStore::open_in_memory().expect("open memory");
    store
        .record_harness_quota(&HarnessQuotaRecord {
            harness_id: "claude-code-sdk".into(),
            plan: Some("max".into()),
            limit_reached: false,
            remaining_credits: None,
            updated_at_ms: 1_000,
            windows: vec![
                QuotaWindowInput {
                    label: None,
                    window_minutes: 300,
                    used_percent: 32.0,
                    resets_at_ms: Some(9_000_000),
                },
                QuotaWindowInput {
                    label: None,
                    window_minutes: 10_080,
                    used_percent: 51.0,
                    resets_at_ms: Some(90_000_000),
                },
                QuotaWindowInput {
                    label: Some("Fable".into()),
                    window_minutes: 10_080,
                    used_percent: 9.0,
                    resets_at_ms: Some(90_000_000),
                },
            ],
        })
        .expect("record initial");

    store
        .merge_quota_window(
            "claude-code-sdk",
            None,
            false,
            &QuotaWindowInput {
                label: None,
                window_minutes: 300,
                used_percent: 44.0,
                resets_at_ms: None,
            },
            2_000,
        )
        .expect("merge 5h window");

    let summary = store.query_summary(2_000).expect("query");
    assert_eq!(summary.quotas.len(), 1);
    let claude = &summary.quotas[0];
    assert_eq!(claude.plan.as_deref(), Some("max"));
    assert_eq!(claude.windows.len(), 3);
    assert_eq!(claude.windows[0].label, None);
    assert_eq!(claude.windows[0].window_minutes, 300);
    assert!((claude.windows[0].used_percent - 44.0).abs() < 0.01);
    assert_eq!(claude.windows[0].resets_at_ms, Some(9_000_000));
    assert_eq!(claude.windows[1].label, None);
    assert!((claude.windows[1].used_percent - 51.0).abs() < 0.01);
    assert_eq!(claude.windows[2].label.as_deref(), Some("Fable"));
    assert!((claude.windows[2].used_percent - 9.0).abs() < 0.01);
}

#[test]
fn quota_remaining_credits_round_trip_and_migrates_legacy_sidecar() {
    let temp = std::env::temp_dir().join(format!(
        "sage-provider-usage-credits-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).expect("create temp dir");
    let db_path = temp.join("provider-usage.db");
    {
        // Seed a legacy sidecar schema without the `remaining_credits` column.
        let conn = rusqlite::Connection::open(&db_path).expect("open legacy");
        conn.execute_batch(
            "CREATE TABLE harness_quota_snapshots (
               harness_id TEXT PRIMARY KEY,
               plan TEXT,
               limit_reached INTEGER NOT NULL DEFAULT 0,
               updated_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE harness_quota_windows (
               harness_id TEXT NOT NULL,
               window_minutes INTEGER NOT NULL,
               label TEXT NOT NULL DEFAULT '',
               used_percent REAL NOT NULL,
               resets_at_ms INTEGER,
               updated_at_ms INTEGER NOT NULL,
               PRIMARY KEY (harness_id, window_minutes, label)
             ) STRICT;
             INSERT INTO harness_quota_snapshots VALUES ('antigravity-acp', NULL, 0, 100);",
        )
        .expect("seed legacy");
    }
    let store = ProviderUsageStore::open_in_directory(&temp).expect("open and migrate");
    store
        .record_harness_quota(&HarnessQuotaRecord {
            harness_id: "antigravity-acp".into(),
            plan: None,
            limit_reached: false,
            remaining_credits: Some(42.5),
            updated_at_ms: 5_000,
            windows: vec![QuotaWindowInput {
                label: Some("Gemini 5h".into()),
                window_minutes: 300,
                used_percent: 25.0,
                resets_at_ms: None,
            }],
        })
        .expect("record with credits");
    let summary = store.query_summary(5_000).expect("query");
    let agy = summary
        .quotas
        .iter()
        .find(|q| q.harness_id == "antigravity-acp")
        .expect("antigravity quota");
    assert_eq!(agy.plan, None);
    assert_eq!(agy.remaining_credits, Some(42.5));
    assert_eq!(agy.windows.len(), 1);
    assert_eq!(agy.windows[0].label.as_deref(), Some("Gemini 5h"));
    drop(store);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn aggregates_multi_provider_spend_windows_and_dedupes_by_turn() {
    let store = ProviderUsageStore::open_in_memory().expect("open memory");
    let now_ms = 10 * DAY_MS;

    // Fallback usage commit first, then enriched spend from adapter (same key).
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-1".into(),
            runtime_epoch: 1,
            turn_id: "turn-1".into(),
            harness_id: "pi".into(),
            provider_hint: None,
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 1_200,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            recorded_at_ms: now_ms - 1_000,
        })
        .expect("base usage");
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-1".into(),
            runtime_epoch: 1,
            turn_id: "turn-1".into(),
            harness_id: "pi".into(),
            provider_hint: Some("anthropic".into()),
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 1_200,
            output_tokens: 400,
            cache_read_tokens: 300,
            cache_write_tokens: 100,
            cost_usd: 0.42,
            recorded_at_ms: now_ms - 900,
        })
        .expect("enriched spend");

    // Weekly-only OpenAI turn (3 days ago)
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-2".into(),
            runtime_epoch: 1,
            turn_id: "turn-2".into(),
            harness_id: "opencode".into(),
            provider_hint: None,
            model_id: Some("openai/gpt-5".into()),
            input_tokens: 5_000,
            output_tokens: 1_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.15,
            recorded_at_ms: now_ms - 3 * DAY_MS,
        })
        .expect("weekly turn");

    store
        .set_budget(&SpendBudgetInput {
            provider_id: "anthropic".into(),
            daily_usd_cap: Some(5.0),
            weekly_usd_cap: Some(25.0),
            updated_at_ms: now_ms,
        })
        .expect("set budget");

    let summary = store.query_summary(now_ms).expect("query");
    assert_eq!(summary.providers.len(), 2);
    let anthropic = &summary.providers[0];
    assert_eq!(anthropic.provider_id, "anthropic");
    assert_eq!(anthropic.day.turn_count, 1);
    assert_eq!(anthropic.day.total_tokens, 2_000);
    assert!((anthropic.day.cost_usd - 0.42).abs() < 1e-6);
    assert_eq!(anthropic.daily_usd_cap, Some(5.0));
    assert_eq!(anthropic.weekly_usd_cap, Some(25.0));

    let openai = &summary.providers[1];
    assert_eq!(openai.provider_id, "openai");
    assert_eq!(openai.day.turn_count, 0);
    assert_eq!(openai.week.turn_count, 1);
    assert_eq!(openai.week.total_tokens, 6_000);
}

#[test]
fn backfills_recent_turns_from_sage_db_connection() {
    let sage = Connection::open_in_memory().expect("sage");
    sage.execute_batch(
        "CREATE TABLE agent_sessions(id TEXT PRIMARY KEY, binding_id TEXT NOT NULL, model_id TEXT);
         CREATE TABLE acp_turn_usage_snapshots(
           session_id TEXT NOT NULL, runtime_epoch INTEGER NOT NULL, turn_id TEXT NOT NULL,
           input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );",
    )
    .expect("schema");
    let now_ms = 20 * DAY_MS;
    sage.execute(
        "INSERT INTO agent_sessions(id, binding_id, model_id) VALUES ('s1', 'opencode', 'openrouter/google/gemini-2.5-pro')",
        [],
    )
    .expect("session");
    sage.execute(
        "INSERT INTO acp_turn_usage_snapshots VALUES ('s1', 1, 't1', 3000, 500, ?1)",
        rusqlite::params![now_ms - 5_000],
    )
    .expect("usage row");

    let store = ProviderUsageStore::open_in_memory().expect("usage store");
    let count = store
        .backfill_from_sage_connection(&sage, now_ms)
        .expect("backfill");
    assert_eq!(count, 1);
    let summary = store.query_summary(now_ms).expect("summary");
    assert_eq!(summary.providers[0].provider_id, "openrouter");
    assert_eq!(summary.providers[0].day.total_tokens, 3_500);
}

#[test]
fn authoritative_turn_spend_replaces_context_snapshot_without_double_counting_cache() {
    let store = ProviderUsageStore::open_in_memory().expect("open memory");
    let now_ms = 10 * DAY_MS;

    // Earlier context-window UsageSnapshot includes cached tokens inside `input_tokens`.
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-cache".into(),
            runtime_epoch: 1,
            turn_id: "turn-cache".into(),
            harness_id: "claude-code-sdk".into(),
            provider_hint: Some("anthropic".into()),
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 100_000, // 10k uncached + 80k cache_read + 10k cache_write
            output_tokens: 500,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            recorded_at_ms: now_ms - 2_000,
        })
        .expect("context snapshot");

    // Authoritative TurnSpend separates uncached input from cache_read/cache_write.
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-cache".into(),
            runtime_epoch: 1,
            turn_id: "turn-cache".into(),
            harness_id: "claude-code-sdk".into(),
            provider_hint: Some("anthropic".into()),
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 10_000,
            output_tokens: 500,
            cache_read_tokens: 80_000,
            cache_write_tokens: 10_000,
            cost_usd: 0.12,
            recorded_at_ms: now_ms - 1_000,
        })
        .expect("authoritative spend");

    // A late context-window UsageSnapshot must not clobber the authoritative breakdown.
    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "sess-cache".into(),
            runtime_epoch: 1,
            turn_id: "turn-cache".into(),
            harness_id: "claude-code-sdk".into(),
            provider_hint: None,
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 100_000,
            output_tokens: 500,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            recorded_at_ms: now_ms,
        })
        .expect("late snapshot");

    let summary = store.query_summary(now_ms).expect("summary");
    let anthropic = summary
        .providers
        .iter()
        .find(|p| p.provider_id == "anthropic")
        .expect("anthropic");
    assert_eq!(anthropic.day.input_tokens, 10_000);
    assert_eq!(anthropic.day.output_tokens, 500);
    assert_eq!(anthropic.day.cache_read_tokens, 80_000);
    assert_eq!(anthropic.day.cache_write_tokens, 10_000);
    assert_eq!(anthropic.day.total_tokens, 100_500);
    assert!((anthropic.day.cost_usd - 0.12).abs() < 1e-6);
}

#[test]
fn aggregates_more_than_4096_weekly_turns_and_prunes_older_than_seven_days() {
    let store = ProviderUsageStore::open_in_memory().expect("open memory");
    let now_ms = 20 * DAY_MS;

    // Seed an expired turn (> 7 days old) plus 4,500 turns inside the 7-day window
    // (1,000 in the last 24h, 3,500 earlier in the week) directly via SQL, then
    // trigger one `record_turn_spend` write to exercise retention pruning + SQL aggregation.
    {
        let conn = store.lock();
        let tx = conn.unchecked_transaction().expect("tx");
        tx.execute(
            "INSERT INTO provider_turn_spend(
               session_id, runtime_epoch, turn_id, harness_id, provider_id, model_id,
               input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
               cost_usd, recorded_at_ms
             ) VALUES ('expired', 1, 'old-turn', 'claude-code-sdk', 'anthropic', 'claude-sonnet-4-5',
                       9999, 9999, 0, 0, 99.0, ?1)",
            rusqlite::params![now_ms - WEEK_MS - 1_000],
        )
        .expect("insert expired");
        let mut insert = tx
            .prepare(
                "INSERT INTO provider_turn_spend(
                   session_id, runtime_epoch, turn_id, harness_id, provider_id, model_id,
                   input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                   cost_usd, recorded_at_ms
                 ) VALUES ('bulk', 1, ?1, 'claude-code-sdk', 'anthropic', 'claude-sonnet-4-5',
                           100, 50, 10, 5, 0.01, ?2)",
            )
            .expect("prepare");
        for idx in 0..4_500_i64 {
            let recorded_at_ms = if idx < 1_000 {
                now_ms - 1_000 - idx
            } else {
                now_ms - 2 * DAY_MS - idx
            };
            insert
                .execute(rusqlite::params![format!("t-{idx}"), recorded_at_ms])
                .expect("insert bulk turn");
        }
        drop(insert);
        tx.commit().expect("commit bulk");
    }

    store
        .record_turn_spend(&TurnSpendInput {
            session_id: "bulk".into(),
            runtime_epoch: 1,
            turn_id: "t-final".into(),
            harness_id: "claude-code-sdk".into(),
            provider_hint: Some("anthropic".into()),
            model_id: Some("claude-sonnet-4-5".into()),
            input_tokens: 100,
            output_tokens: 50,
            cache_read_tokens: 10,
            cache_write_tokens: 5,
            cost_usd: 0.01,
            recorded_at_ms: now_ms,
        })
        .expect("record final turn");

    let summary = store.query_summary(now_ms).expect("query summary");
    assert_eq!(summary.providers.len(), 1);
    let anthropic = &summary.providers[0];
    assert_eq!(anthropic.provider_id, "anthropic");
    assert_eq!(anthropic.harnesses, vec!["claude-code-sdk".to_owned()]);
    assert_eq!(anthropic.day.turn_count, 1_001);
    assert_eq!(anthropic.day.total_tokens, 1_001 * 165);
    assert!((anthropic.day.cost_usd - 10.01).abs() < 1e-4);
    assert_eq!(anthropic.week.turn_count, 4_501);
    assert_eq!(anthropic.week.total_tokens, 4_501 * 165);
    assert!((anthropic.week.cost_usd - 45.01).abs() < 1e-4);

    // Confirm the expired row was pruned by `record_turn_spend`.
    let total_rows: i64 = store
        .lock()
        .query_row("SELECT COUNT(*) FROM provider_turn_spend", [], |row| {
            row.get(0)
        })
        .expect("count rows");
    assert_eq!(total_rows, 4_501);
}

#[test]
fn clear_harness_quota_removes_both_summary_and_windows() {
    let store = ProviderUsageStore::open_in_memory().expect("open memory");
    let now_ms = 10 * DAY_MS;
    store
        .record_harness_quota(&HarnessQuotaRecord {
            harness_id: "antigravity-acp".into(),
            plan: Some("Pro".into()),
            limit_reached: false,
            remaining_credits: Some(12.5),
            updated_at_ms: now_ms,
            windows: vec![QuotaWindowInput {
                label: Some("5h · Gemini".into()),
                window_minutes: 300,
                used_percent: 25.0,
                resets_at_ms: Some(1_800_000_000_000),
            }],
        })
        .expect("record quota");
    assert_eq!(store.query_summary(now_ms).unwrap().quotas.len(), 1);
    store
        .clear_harness_quota("antigravity-acp")
        .expect("clear quota");
    assert!(store.query_summary(now_ms).unwrap().quotas.is_empty());
    let win_count: i64 = store
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM harness_quota_windows WHERE harness_id = 'antigravity-acp'",
            [],
            |row| row.get(0),
        )
        .expect("count quota windows");
    assert_eq!(win_count, 0);
}
