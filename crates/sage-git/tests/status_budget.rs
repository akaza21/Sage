use std::{fs, io::Write, path::Path, process::Command, time::Instant};

use sage_git::status;
use sage_test_support::temp_dir::TestTempDir as TempDir;
use sage_workspace::Workspace;
use serde_json::Value;

const PACKAGES: usize = 50;
const SUBDIRS_PER_PACKAGE: usize = 5;
const FILES_PER_SUBDIR: usize = 10;
const MODIFIED_SUBDIRS_PER_PACKAGE: usize = 3;
const STAGED_FILES: usize = 25;
const UNTRACKED_FILES: usize = PACKAGES;
const EXPECTED_COMMITTED_FILES: usize = PACKAGES * SUBDIRS_PER_PACKAGE * FILES_PER_SUBDIR;
const EXPECTED_MODIFIED_FILES: usize = PACKAGES * MODIFIED_SUBDIRS_PER_PACKAGE;
const EXPECTED_CHANGES: usize = EXPECTED_MODIFIED_FILES + UNTRACKED_FILES;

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

fn run_fixture_git(root: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()
        .expect("spawn fixture git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn percentile_95(samples: &[f64]) -> f64 {
    assert!(!samples.is_empty(), "samples must not be empty");
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (sorted.len() * 95).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

#[test]
fn git_status_refresh_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms("gitStatusP95Ms");
    let fixture = TempDir::new("sage-git-status-budget");
    let root = fixture.path();

    run_fixture_git(root, &["init", "-q", "-b", "main"]);
    run_fixture_git(root, &["config", "user.email", "sage@example.invalid"]);
    run_fixture_git(root, &["config", "user.name", "Sage Budget"]);
    run_fixture_git(root, &["config", "core.autocrlf", "false"]);
    run_fixture_git(root, &["config", "commit.gpgsign", "false"]);

    let mut committed_count = 0_usize;
    for package_index in 0..PACKAGES {
        for subdir_index in 0..SUBDIRS_PER_PACKAGE {
            let dir = root
                .join("packages")
                .join(format!("pkg_{package_index:02}"))
                .join(format!("mod_{subdir_index:02}"));
            fs::create_dir_all(&dir).expect("create fixture dir");
            for file_index in 0..FILES_PER_SUBDIR {
                let content = format!(
                    "pub fn entry_{package_index}_{subdir_index}_{file_index}(value: usize) -> usize {{\n    value + {file_index}\n}}\n"
                );
                fs::write(dir.join(format!("file_{file_index:02}.rs")), content)
                    .expect("write fixture file");
                committed_count += 1;
            }
        }
    }
    assert_eq!(committed_count, EXPECTED_COMMITTED_FILES);
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "initial large fixture"]);

    let mut staged_paths = Vec::with_capacity(STAGED_FILES);
    for package_index in 0..PACKAGES {
        for subdir_index in 0..MODIFIED_SUBDIRS_PER_PACKAGE {
            let relative =
                format!("packages/pkg_{package_index:02}/mod_{subdir_index:02}/file_00.rs");
            let path = root.join(&relative);
            fs::write(
                &path,
                format!(
                    "pub fn entry_{package_index}_{subdir_index}_0(value: usize) -> usize {{\n    value + 42\n}}\n"
                ),
            )
            .expect("modify tracked file");
            if staged_paths.len() < STAGED_FILES {
                staged_paths.push(relative);
            }
        }
    }
    let mut stage_args = Vec::with_capacity(staged_paths.len() + 2);
    stage_args.push("add");
    stage_args.push("--");
    for path in &staged_paths {
        stage_args.push(path.as_str());
    }
    run_fixture_git(root, &stage_args);

    for untracked in 0..UNTRACKED_FILES {
        fs::write(
            root.join("packages")
                .join(format!("pkg_{untracked:02}"))
                .join(format!("untracked_{untracked:02}.rs")),
            "pub const UNTRACKED: bool = true;\n",
        )
        .expect("write untracked file");
    }

    let workspace = Workspace::open("project-budget", "root-budget", root).expect("open workspace");
    let runtime = tokio::runtime::Runtime::new().expect("create tokio runtime");

    let warmup = runtime.block_on(status(&workspace)).expect("warmup status");
    assert_eq!(warmup.state, "repository");
    assert_eq!(warmup.changes.len(), EXPECTED_CHANGES);

    let iterations = 20;
    let mut samples_ms = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let started = Instant::now();
        let projected = runtime
            .block_on(status(&workspace))
            .expect("refresh status");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(projected.state, "repository");
        assert_eq!(projected.changes.len(), EXPECTED_CHANGES);
        samples_ms.push(elapsed_ms);
    }

    let p95_ms = percentile_95(&samples_ms);
    let _ = writeln!(
        std::io::stdout().lock(),
        "git_status_budget committed={EXPECTED_COMMITTED_FILES} modified={EXPECTED_MODIFIED_FILES} untracked={UNTRACKED_FILES} p95_ms={p95_ms:.2} budget_ms={budget_ms:.2}"
    );
    assert!(
        p95_ms <= budget_ms,
        "gitStatusP95Ms budget exceeded: p95={p95_ms:.2}ms > budget={budget_ms:.2}ms (samples={samples_ms:?})"
    );
}
