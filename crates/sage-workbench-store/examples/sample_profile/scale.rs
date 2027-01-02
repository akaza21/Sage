//! Reproducible scale profile & benchmark driver for `#1424` / `#1429` / `#1430`.
//!
//! Uses `sage_acp_store::scale_fixture` without touching production 512/4,096
//! quota constants. Emits deterministic JSON metrics for creation, reopen,
//! first-50 active/archived paging, storage headroom, search catch-up,
//! read-only cleanup preview, and clean shutdown WAL convergence.

use std::{
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use sage_acp_store::{
    ThreadSummaryQuery, ThreadSummaryScope, ThreadSummarySort, open_migrated_database,
    scale_fixture::{
        ProjectLayout, ScaleFixtureReport, ScaleFixtureSpec, build_scale_fixture,
        open_oversized_fixture_database,
    },
};
use sage_db::{database::DatabaseOptions, physical_storage::StorageLimits};
use sage_workbench_store::{
    CleanupScope, ProjectChatSearchRequest, READER_BUSY_TIMEOUT, SettingsStore,
    catchup_project_chat_search_to_completion, checkpoint_and_close_workbench_within,
    load_storage_headroom, page_thread_summaries, preview_cleanup,
    scan_external_storage_for_database, search_project_chats,
};
use serde::Serialize;

use crate::profile::Outcome;

const WARMUP_RUNS: usize = 5;
const DEFAULT_MEASURED_RUNS: usize = 30;

#[derive(Debug, Clone)]
pub(crate) struct ScaleCli {
    pub seed: u64,
    pub roots: usize,
    pub archived_pct: u8,
    pub concentrated: bool,
    pub projects: Option<usize>,
    pub include_payloads: bool,
    pub include_children: bool,
    pub iterations: usize,
}

impl Default for ScaleCli {
    fn default() -> Self {
        Self {
            seed: 1424,
            roots: 512,
            archived_pct: 50,
            concentrated: false,
            projects: None,
            include_payloads: true,
            include_children: true,
            iterations: DEFAULT_MEASURED_RUNS,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LatencySummary {
    samples: usize,
    p50_us: u64,
    p95_us: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScaleRunReport {
    fixture: ScaleFixtureReport,
    reopen_us: u64,
    first50_active: LatencySummary,
    first50_archived: LatencySummary,
    headroom: LatencySummary,
    limiting_dimension: String,
    limiting_utilization_bps: u32,
    search_catchup_ms: u64,
    search_warm: LatencySummary,
    cleanup_preview: LatencySummary,
    external_scan_us: u64,
    shutdown_us: u64,
    post_shutdown_wal_bytes: u64,
}

pub(crate) fn parse_and_run(args: &[String]) -> Outcome<String> {
    let Some(folder) = args.first() else {
        return Err(usage().into());
    };
    let mut cli = ScaleCli::default();
    let mut index = 1;
    while index < args.len() {
        let next_value = |i: &mut usize, flag: &str| -> Outcome<&str> {
            *i += 1;
            args.get(*i)
                .map(String::as_str)
                .ok_or_else(|| format!("missing value for {flag}").into())
        };
        match args[index].as_str() {
            "--seed" => cli.seed = next_value(&mut index, "--seed")?.parse()?,
            "--roots" => cli.roots = next_value(&mut index, "--roots")?.parse()?,
            "--archived-pct" => {
                cli.archived_pct = next_value(&mut index, "--archived-pct")?.parse()?;
            }
            "--concentrated" => cli.concentrated = true,
            "--projects" => {
                cli.projects = Some(next_value(&mut index, "--projects")?.parse()?);
            }
            "--no-payloads" => cli.include_payloads = false,
            "--no-children" => cli.include_children = false,
            "--iterations" => {
                cli.iterations = next_value(&mut index, "--iterations")?.parse()?;
            }
            other => return Err(format!("unknown scale option `{other}`\n{}", usage()).into()),
        }
        index += 1;
    }
    run_scale(Path::new(folder), cli)
}

fn usage() -> &'static str {
    "usage: sample_profile scale <folder> [--seed N] [--roots N] [--archived-pct 0..100] [--concentrated] [--projects N] [--no-payloads] [--no-children] [--iterations N]"
}

fn run_scale(folder: &Path, cli: ScaleCli) -> Outcome<String> {
    if folder.exists() {
        return Err(format!("{} already exists; name a new folder", folder.display()).into());
    }
    let db_path = folder.join("sage.db");
    let settings_path = folder.join("settings.db");
    let layout = if cli.concentrated {
        ProjectLayout::Concentrated
    } else {
        let per_project = sage_core::limits::LIMITS.durable.chats_per_project as usize;
        ProjectLayout::Distributed {
            project_count: cli
                .projects
                .unwrap_or_else(|| cli.roots.div_ceil(per_project).max(1)),
        }
    };
    let spec = ScaleFixtureSpec {
        seed: cli.seed,
        root_count: cli.roots,
        archived_pct: cli.archived_pct.min(100),
        layout,
        include_families: true,
        include_payloads: cli.include_payloads,
        include_child_snapshots: cli.include_children,
        sync_summaries: true,
        batch_size: 256,
    };
    let (db, fixture) = build_scale_fixture(&db_path, spec)?;
    drop(db);

    let reopen_start = Instant::now();
    let db = if spec.requires_oversized_schema() {
        open_oversized_fixture_database(&db_path)?
    } else {
        open_migrated_database(
            &db_path,
            DatabaseOptions {
                reader_busy_timeout: READER_BUSY_TIMEOUT,
                storage_limits: StorageLimits::production(),
            },
        )?
    };
    let settings = SettingsStore::open(&settings_path)?;
    let reopen_us = reopen_start.elapsed().as_micros().min(u64::MAX as u128) as u64;

    let first_project: String = db.read_connection().query_row(
        "SELECT id FROM projects WHERE kind='user' ORDER BY id LIMIT 1",
        [],
        |row| row.get(0),
    )?;

    let iterations = cli.iterations.max(1);
    let first50_active = measure(WARMUP_RUNS, iterations, || {
        page_thread_summaries(
            &db,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Active,
                sort: ThreadSummarySort::UpdatedAt,
                limit: 50,
                ..Default::default()
            },
        )
        .map(|_| ())
    })?;
    let first50_archived = measure(WARMUP_RUNS, iterations, || {
        page_thread_summaries(
            &db,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Archived,
                sort: ThreadSummarySort::UpdatedAt,
                limit: 50,
                ..Default::default()
            },
        )
        .map(|_| ())
    })?;

    let headroom_snapshot = load_storage_headroom(&db)?;
    let headroom = measure(WARMUP_RUNS, iterations, || {
        load_storage_headroom(&db).map(|_| ())
    })?;

    let catchup_start = Instant::now();
    catchup_project_chat_search_to_completion(&db, &first_project, 512, None)?;
    let search_catchup_ms = catchup_start.elapsed().as_millis().min(u64::MAX as u128) as u64;

    let search_req = ProjectChatSearchRequest {
        project_id: first_project.clone(),
        project_generation: 0,
        expected_transition_epoch: 0,
        query: "fixture".into(),
    };
    let search_warm = measure(WARMUP_RUNS, iterations, || {
        search_project_chats(&db, &search_req).map(|_| ())
    })?;

    let cleanup_preview = measure(WARMUP_RUNS, iterations, || {
        preview_cleanup(&db, &first_project, CleanupScope::Archived).map(|_| ())
    })?;

    let cancel = AtomicBool::new(false);
    let ext_start = Instant::now();
    let _ = scan_external_storage_for_database(&db, None, &cancel)?;
    let external_scan_us = ext_start.elapsed().as_micros().min(u64::MAX as u128) as u64;

    let shutdown_start = Instant::now();
    let _ = checkpoint_and_close_workbench_within(&db, &settings, Duration::from_millis(250))?;
    let shutdown_us = shutdown_start.elapsed().as_micros().min(u64::MAX as u128) as u64;
    let wal_path = folder.join("sage.db-wal");
    let post_shutdown_wal_bytes = std::fs::metadata(wal_path).map_or(0, |m| m.len());

    let report = ScaleRunReport {
        fixture,
        reopen_us,
        first50_active,
        first50_archived,
        headroom,
        limiting_dimension: format!("{:?}", headroom_snapshot.limiting_quota.dimension),
        limiting_utilization_bps: headroom_snapshot.limiting_quota.utilization_bps,
        search_catchup_ms,
        search_warm,
        cleanup_preview,
        external_scan_us,
        shutdown_us,
        post_shutdown_wal_bytes,
    };
    Ok(serde_json::to_string_pretty(&report)?)
}

fn measure<E: std::error::Error + 'static>(
    warmups: usize,
    iterations: usize,
    mut op: impl FnMut() -> Result<(), E>,
) -> Outcome<LatencySummary> {
    for _ in 0..warmups {
        op()?;
    }
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        op()?;
        samples.push(start.elapsed().as_micros().min(u64::MAX as u128) as u64);
    }
    samples.sort_unstable();
    let p50_us = samples[samples.len() / 2];
    let p95_idx = (samples.len().saturating_mul(95) / 100).min(samples.len().saturating_sub(1));
    let p95_us = samples[p95_idx];
    Ok(LatencySummary {
        samples: samples.len(),
        p50_us,
        p95_us,
    })
}
