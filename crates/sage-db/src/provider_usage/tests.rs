use super::*;
use rusqlite::Connection;
use sage_test_support::temp_dir::TestTempDir;

const NOW: i64 = 20 * DAY_MS;

fn window(label: Option<&str>, window_minutes: i64, used_percent: f64) -> QuotaWindowInput {
    QuotaWindowInput {
        label: label.map(str::to_owned),
        window_minutes,
        used_percent,
        resets_at_ms: Some(9_000_000),
    }
}

fn quota(windows: Vec<QuotaWindowInput>) -> HarnessQuotaRecord {
    HarnessQuotaRecord {
        harness_id: "antigravity-acp".into(),
        plan: Some("Pro".into()),
        limit_reached: false,
        remaining_credits: Some(42.5),
        updated_at_ms: 1_000,
        windows,
    }
}

fn spend(turn: &str, model: &str, recorded_at_ms: i64) -> TurnSpendInput {
    TurnSpendInput {
        session_id: "session".into(),
        runtime_epoch: 1,
        turn_id: turn.into(),
        harness_id: "pi".into(),
        provider_hint: None,
        model_id: Some(model.into()),
        input_tokens: 100,
        output_tokens: 50,
        cache_read_tokens: 10,
        cache_write_tokens: 5,
        cost_usd: 0.01,
        recorded_at_ms,
    }
}

#[test]
fn a_model_and_its_harness_name_the_provider_that_is_paid() {
    for (model, hint, harness, provider) in [
        (Some("claude-sonnet-4-5"), None, "pi", "anthropic"),
        (
            Some("openrouter/anthropic/claude-3.7-sonnet"),
            None,
            "pi",
            "openrouter",
        ),
        (Some("gpt-5.1-codex"), None, "codex", "openai"),
        (Some("o3-mini"), None, "pi", "openai"),
        (Some("gemini-2.5-pro"), None, "opencode", "google"),
        (
            Some("google-gemini-cli/gemini-2.5-flash"),
            Some("google-gemini-cli"),
            "pi",
            "google",
        ),
        (Some("xai/grok-4"), None, "opencode", "xai"),
        (Some("deepseek-chat"), None, "pi", "deepseek"),
        (None, Some("openai-codex"), "pi", "openai"),
        (
            Some("custom-local-model"),
            None,
            "claude-code-sdk",
            "anthropic",
        ),
    ] {
        assert_eq!(
            derive_provider_from_model(model, hint, Some(harness)),
            provider,
            "{model:?}"
        );
    }
}

#[test]
fn a_reported_quota_window_replaces_only_itself_until_the_quota_is_cleared() {
    let store = ProviderUsageStore::open_in_memory().unwrap();
    let week = window(None, 10_080, 51.0);
    let labelled = window(Some("Fable"), 10_080, 9.0);
    let reported = vec![window(None, 300, 32.0), week, labelled];
    store.record_harness_quota(&quota(reported)).unwrap();
    let without_reset = QuotaWindowInput {
        resets_at_ms: None,
        ..window(None, 300, 44.0)
    };
    store
        .merge_quota_window("antigravity-acp", None, false, &without_reset, 2_000)
        .unwrap();
    let stored = &store.query_summary(2_000).unwrap().quotas[0];
    assert_eq!(stored.plan.as_deref(), Some("Pro"));
    let windows: Vec<_> = stored
        .windows
        .iter()
        .map(|window| (window.label.as_deref(), window.used_percent))
        .collect();
    assert_eq!(windows, [(None, 44.0), (None, 51.0), (Some("Fable"), 9.0)]);
    assert_eq!(stored.windows[0].resets_at_ms, Some(9_000_000));

    store.clear_harness_quota("antigravity-acp").unwrap();
    assert!(store.query_summary(2_000).unwrap().quotas.is_empty());
    let windows: i64 = store
        .lock()
        .query_row("SELECT COUNT(*) FROM harness_quota_windows", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(windows, 0);
}

#[test]
fn an_old_database_gains_the_remaining_credits() {
    let directory = TestTempDir::new("sage-provider-usage");
    Connection::open(directory.join("provider-usage.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE harness_quota_snapshots (
               harness_id TEXT PRIMARY KEY,
               plan TEXT,
               limit_reached INTEGER NOT NULL DEFAULT 0,
               updated_at_ms INTEGER NOT NULL
             ) STRICT;
             INSERT INTO harness_quota_snapshots VALUES ('codex', 'Plus', 0, 100);",
        )
        .unwrap();
    let store = ProviderUsageStore::open_in_directory(&directory).unwrap();
    store.record_harness_quota(&quota(Vec::new())).unwrap();
    let mut quotas = store.query_summary(1_000).unwrap().quotas;
    quotas.sort_by(|left, right| left.harness_id.cmp(&right.harness_id));
    assert_eq!(quotas[0].remaining_credits, Some(42.5));
    assert_eq!(quotas[1].plan.as_deref(), Some("Plus"));
}

#[test]
fn spend_adds_up_per_provider_with_its_budget_and_drops_turns_past_a_week() {
    let store = ProviderUsageStore::open_in_memory().unwrap();
    let store_directly = |turn: String, recorded_at_ms: i64| {
        store
            .lock()
            .execute(
                "INSERT INTO provider_turn_spend(session_id,runtime_epoch,turn_id,harness_id,provider_id,model_id,
                   input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,cost_usd,recorded_at_ms)
                 VALUES('session',1,?1,'pi','anthropic','claude-sonnet-4-5',100,50,10,5,0.01,?2)",
                (turn, recorded_at_ms),
            )
            .unwrap();
    };
    store_directly("expired".into(), NOW - WEEK_MS - 1_000);
    for index in 0..4_500 {
        let age = if index < 1_000 { 0 } else { 2 * DAY_MS };
        store_directly(format!("turn-{index}"), NOW - 1 - age - index);
    }
    let budget = SpendBudgetInput {
        provider_id: "anthropic".into(),
        daily_usd_cap: Some(5.0),
        weekly_usd_cap: Some(25.0),
        updated_at_ms: NOW,
    };
    store.set_budget(&budget).unwrap();
    for turn in [
        spend("last", "claude-sonnet-4-5", NOW),
        spend("other provider", "openai/gpt-5", NOW - 3 * DAY_MS),
    ] {
        store.record_turn_spend(&turn).unwrap();
    }

    let providers = store.query_summary(NOW).unwrap().providers;
    let anthropic = &providers[0];
    assert_eq!(anthropic.provider_id, "anthropic");
    assert_eq!(anthropic.harnesses, ["pi"]);
    assert_eq!(
        (anthropic.daily_usd_cap, anthropic.weekly_usd_cap),
        (Some(5.0), Some(25.0))
    );
    for (totals, turns, cost) in [
        (&anthropic.day, 1_001, 10.01),
        (&anthropic.week, 4_501, 45.01),
    ] {
        assert_eq!(
            (totals.turn_count, totals.total_tokens),
            (turns, turns * 165)
        );
        assert!((totals.cost_usd - cost).abs() < 1e-4, "{turns}");
    }
    let openai = &providers[1];
    assert_eq!(openai.provider_id, "openai");
    assert_eq!((openai.day.turn_count, openai.week.turn_count), (0, 1));
    let stored: i64 = store
        .lock()
        .query_row("SELECT COUNT(*) FROM provider_turn_spend", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, 4_502);
}

#[test]
fn a_turn_counts_its_reported_spend_once_and_not_its_context_size() {
    let store = ProviderUsageStore::open_in_memory().unwrap();
    let context_size = TurnSpendInput {
        input_tokens: 100_000,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost_usd: 0.0,
        ..spend("turn", "claude-sonnet-4-5", NOW)
    };
    let reported = TurnSpendInput {
        cache_read_tokens: 80_000,
        cache_write_tokens: 10_000,
        cost_usd: 0.12,
        ..spend("turn", "claude-sonnet-4-5", NOW)
    };
    for report in [&context_size, &reported, &context_size] {
        store.record_turn_spend(report).unwrap();
    }
    let day = &store.query_summary(NOW).unwrap().providers[0].day;
    assert_eq!(
        (day.input_tokens, day.cache_read_tokens, day.total_tokens),
        (100, 80_000, 90_150)
    );
    assert_eq!(day.cache_write_tokens, 10_000);
    assert!((day.cost_usd - 0.12).abs() < 1e-6);
    assert_eq!(day.turn_count, 1);
}

#[test]
fn turns_from_before_the_usage_database_are_filled_in() {
    let sage = Connection::open_in_memory().unwrap();
    sage.execute_batch(&format!(
        "CREATE TABLE agent_sessions(id TEXT PRIMARY KEY, binding_id TEXT NOT NULL, model_id TEXT);
         CREATE TABLE acp_turn_usage_snapshots(
           session_id TEXT NOT NULL, runtime_epoch INTEGER NOT NULL, turn_id TEXT NOT NULL,
           input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         INSERT INTO agent_sessions VALUES ('s1', 'opencode', 'openrouter/google/gemini-2.5-pro');
         INSERT INTO acp_turn_usage_snapshots VALUES ('s1', 1, 't1', 3000, 500, {NOW});"
    ))
    .unwrap();
    let store = ProviderUsageStore::open_in_memory().unwrap();
    assert_eq!(store.backfill_from_sage_connection(&sage, NOW).unwrap(), 1);
    let provider = &store.query_summary(NOW).unwrap().providers[0];
    assert_eq!(provider.provider_id, "openrouter");
    assert_eq!(provider.day.total_tokens, 3_500);
}
