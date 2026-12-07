use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

use sage_workspace::{
    Workspace,
    path_index::{
        self, IndexInputs,
        query::{Outcome, QuickOpenQuery},
    },
    search::{
        helper_process,
        helper_protocol::{HelperRequest, HelperRoot, run_stdio_helper_if_requested},
        types::WorkspaceSearchRequest,
    },
};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create temp directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ProjectIndexGuard(String);

impl ProjectIndexGuard {
    fn new(project_id: String) -> Self {
        path_index::focus_project(&project_id);
        Self(project_id)
    }
}

impl Drop for ProjectIndexGuard {
    fn drop(&mut self) {
        path_index::forget_project(&self.0);
    }
}

fn read_runtime_budget_ms(key: &str) -> f64 {
    let budget_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("performance")
        .join("budgets.json");
    let raw = fs::read_to_string(&budget_path).expect("read docs/performance/budgets.json");
    let parsed: Value = serde_json::from_str(&raw).expect("parse budgets.json");
    let value = parsed
        .get("runtime")
        .and_then(|runtime| runtime.get(key))
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("missing numeric runtime.{key} in budgets.json"));
    assert!(
        value.is_finite() && value > 0.0,
        "runtime.{key} must be positive"
    );
    value
}

fn percentile_95(samples: &[f64]) -> f64 {
    assert!(!samples.is_empty(), "samples must not be empty");
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (sorted.len() * 95).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn populate_workspace_fixture(root: &Path) -> usize {
    let mut needle_files = 0;
    for pkg in 0..10 {
        let dir = root.join("src").join(format!("pkg_{pkg:02}"));
        fs::create_dir_all(&dir).expect("create package directory");
        for module in 0..20 {
            let mut body = String::with_capacity(512);
            for line in 0..18 {
                body.push_str(&format!(
                    "export const value_{pkg}_{module}_{line} = {line};\n"
                ));
            }
            if module < 3 && needle_files < 25 {
                body.push_str("export const marker = 'sageBudgetSearchNeedle';\n");
                needle_files += 1;
            }
            fs::write(dir.join(format!("module_{module:02}.ts")), body)
                .expect("write fixture module");
        }
    }
    fs::write(
        root.join("src")
            .join("pkg_07")
            .join("quick_open_budget_target.ts"),
        "export const quickOpenTarget = true;\n",
    )
    .expect("write quick open target file");
    needle_files
}

fn quick_open_first_result_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms("quickOpenFirstResultP95Ms");
    let fixture = TempDir::new("sage-quick-open-budget");
    populate_workspace_fixture(fixture.path());

    let project_id = format!("project-quick-open-{}", Uuid::new_v4());
    let workspace = Workspace::open(&project_id, "root-budget", fixture.path())
        .expect("open fixture workspace");
    let inputs = IndexInputs {
        project_id: project_id.clone(),
        roots: vec![("root-budget".into(), workspace.root().to_path_buf())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: None,
    };

    let _index_guard = ProjectIndexGuard::new(project_id.clone());
    let ticket = path_index::ticket();

    let warmup = path_index::query::run(
        &inputs,
        &QuickOpenQuery {
            text: "quick_open_budget",
            limit: 50,
            generation: 1,
            session: 1,
            recent: &[],
            browse: false,
        },
        ticket,
    );
    match warmup {
        Outcome::Ready { results, files, .. } => {
            assert!(files >= 201, "expected indexed fixture files, got {files}");
            assert_eq!(
                results.first().map(|item| item.relative_path.as_str()),
                Some("src/pkg_07/quick_open_budget_target.ts")
            );
        }
        Outcome::Superseded => panic!("warmup quick-open query unexpectedly superseded"),
    }

    let iterations = 20_usize;
    let mut samples_ms = Vec::with_capacity(iterations);
    for generation in (2_u64..).take(iterations) {
        let started = Instant::now();
        let outcome = path_index::query::run(
            &inputs,
            &QuickOpenQuery {
                text: "quick_open_budget",
                limit: 50,
                generation,
                session: 1,
                recent: &[],
                browse: false,
            },
            ticket,
        );
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        match outcome {
            Outcome::Ready { results, .. } => {
                assert_eq!(
                    results.first().map(|item| item.relative_path.as_str()),
                    Some("src/pkg_07/quick_open_budget_target.ts")
                );
            }
            Outcome::Superseded => panic!("quick-open query unexpectedly superseded"),
        }
        samples_ms.push(elapsed_ms);
    }

    drop(_index_guard);

    let p95_ms = percentile_95(&samples_ms);
    assert!(
        p95_ms <= budget_ms,
        "quickOpenFirstResultP95Ms budget exceeded: p95={p95_ms:.2}ms > budget={budget_ms:.2}ms (samples={samples_ms:?})"
    );
}

fn search_first_batch_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms("searchFirstBatchP95Ms");
    let fixture = TempDir::new("sage-search-batch-budget");
    let expected_matches = populate_workspace_fixture(fixture.path());

    let workspace = Workspace::open("project-test", "root-budget", fixture.path())
        .expect("open fixture workspace");
    let search_request: WorkspaceSearchRequest = serde_json::from_value(json!({
        "requestId": "request-budget",
        "projectId": "project-test",
        "expectedTransitionEpoch": 0,
        "query": "sageBudgetSearchNeedle",
    }))
    .expect("construct workspace search request");
    let make_request = || {
        HelperRequest::new(
            search_request.clone(),
            vec![HelperRoot {
                root_id: "root-budget".into(),
                root_name: "fixture".into(),
                project_id: "project-test".into(),
                absolute_path: workspace.root().to_path_buf(),
            }],
            None,
        )
    };

    let runtime = tokio::runtime::Runtime::new().expect("create tokio runtime");
    let run_once = || {
        runtime.block_on(async {
            let (_cancel, receiver) = oneshot::channel();
            helper_process::run(make_request(), receiver).await
        })
    };

    let warmup = run_once().expect("warmup workspace search");
    let warmup_json = serde_json::to_value(&warmup).expect("serialize warmup response");
    assert_eq!(
        warmup_json
            .get("matches")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(expected_matches)
    );

    let iterations = 20;
    let mut samples_ms = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let started = Instant::now();
        let response = run_once().expect("workspace search batch");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let json = serde_json::to_value(&response).expect("serialize search response");
        assert_eq!(
            json.get("matches").and_then(Value::as_array).map(Vec::len),
            Some(expected_matches)
        );
        samples_ms.push(elapsed_ms);
    }

    let p95_ms = percentile_95(&samples_ms);
    assert!(
        p95_ms <= budget_ms,
        "searchFirstBatchP95Ms budget exceeded: p95={p95_ms:.2}ms > budget={budget_ms:.2}ms (samples={samples_ms:?})"
    );
}

struct HarnessOptions {
    list: bool,
    ignored: bool,
    exact: bool,
    filters: Vec<String>,
    skips: Vec<String>,
}

fn parse_harness_options(args: impl IntoIterator<Item = String>) -> HarnessOptions {
    let mut opts = HarnessOptions {
        list: false,
        ignored: false,
        exact: false,
        filters: Vec::new(),
        skips: Vec::new(),
    };
    let mut iter = args.into_iter();
    let mut after_double_dash = false;
    while let Some(arg) = iter.next() {
        if after_double_dash {
            opts.filters.push(arg);
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            continue;
        }
        if arg == "--list" {
            opts.list = true;
        } else if arg == "--ignored" {
            opts.ignored = true;
        } else if arg == "--exact" {
            opts.exact = true;
        } else if let Some(skip) = arg.strip_prefix("--skip=") {
            opts.skips.push(skip.to_owned());
        } else if arg == "--skip" {
            if let Some(skip) = iter.next() {
                opts.skips.push(skip);
            }
        } else if matches!(
            arg.as_str(),
            "--format" | "--test-threads" | "--color" | "--logfile" | "--shuffle-seed" | "-Z"
        ) {
            let _ = iter.next();
        } else if arg.starts_with('-') {
            continue;
        } else {
            opts.filters.push(arg);
        }
    }
    opts
}

fn matches_pattern(name: &str, pattern: &str, exact: bool) -> bool {
    if exact {
        name == pattern
    } else {
        name.contains(pattern)
    }
}

fn test_selected(name: &str, opts: &HarnessOptions) -> bool {
    let included = opts.filters.is_empty()
        || opts
            .filters
            .iter()
            .any(|filter| matches_pattern(name, filter, opts.exact));
    let skipped = opts
        .skips
        .iter()
        .any(|skip| matches_pattern(name, skip, opts.exact));
    included && !skipped
}

fn main() {
    run_stdio_helper_if_requested();
    let opts = parse_harness_options(std::env::args().skip(1));
    let tests: [(&str, fn()); 2] = [
        (
            "quick_open_first_result_p95_stays_within_budget",
            quick_open_first_result_p95_stays_within_budget,
        ),
        (
            "search_first_batch_p95_stays_within_budget",
            search_first_batch_p95_stays_within_budget,
        ),
    ];

    if opts.list {
        if opts.ignored {
            return;
        }
        let mut stdout = std::io::stdout().lock();
        for (name, _) in tests {
            if test_selected(name, &opts) {
                writeln!(stdout, "{name}: test").expect("write test listing");
            }
        }
        return;
    }

    if opts.ignored {
        return;
    }

    for (name, test_fn) in tests {
        if test_selected(name, &opts) {
            test_fn();
        }
    }
}
