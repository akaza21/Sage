use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use sage_git::status;
use sage_workspace::Workspace;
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

fn read_runtime_budget_ms(key: &str) -> f64 {
    let budget_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("performance")
        .join("budgets.json");
    let raw = fs::read_to_string(&budget_path).expect("read docs/performance/budgets.json");
    let runtime_pos = raw
        .find("\"runtime\"")
        .expect("runtime section in budgets.json");
    let after_runtime = &raw[runtime_pos..];
    let open_brace = after_runtime
        .find('{')
        .expect("opening brace for runtime section");
    let close_brace = after_runtime[open_brace..]
        .find('}')
        .expect("closing brace for runtime section");
    let runtime_block = &after_runtime[open_brace..open_brace + close_brace + 1];
    let needle = format!("\"{key}\"");
    let key_pos = runtime_block
        .find(&needle)
        .unwrap_or_else(|| panic!("missing runtime.{key} in budgets.json"));
    let after_colon = runtime_block[key_pos + needle.len()..]
        .split_once(':')
        .expect("colon after runtime key")
        .1
        .trim_start();
    let numeric: String = after_colon
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    let value: f64 = numeric
        .parse()
        .unwrap_or_else(|_| panic!("invalid numeric value for runtime.{key}: {numeric:?}"));
    assert!(
        value.is_finite() && value > 0.0,
        "runtime.{key} must be positive"
    );
    value
}

fn run_fixture_git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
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

    for dir_index in 0..6 {
        let dir = root.join("src").join(format!("mod_{dir_index:02}"));
        fs::create_dir_all(&dir).expect("create fixture dir");
        for file_index in 0..10 {
            let content = format!(
                "pub fn entry_{dir_index}_{file_index}(value: usize) -> usize {{\n    value + {file_index}\n}}\n"
            );
            fs::write(dir.join(format!("file_{file_index:02}.rs")), content)
                .expect("write fixture file");
        }
    }
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "initial fixture"]);

    for modified in 0..5 {
        let path = root
            .join("src")
            .join(format!("mod_{modified:02}"))
            .join("file_00.rs");
        fs::write(
            &path,
            format!("pub fn entry_{modified}_0(value: usize) -> usize {{\n    value + 42\n}}\n"),
        )
        .expect("modify tracked file");
    }
    run_fixture_git(
        root,
        &["add", "src/mod_00/file_00.rs", "src/mod_01/file_00.rs"],
    );
    for untracked in 0..3 {
        fs::write(
            root.join("src").join(format!("untracked_{untracked}.rs")),
            "pub const UNTRACKED: bool = true;\n",
        )
        .expect("write untracked file");
    }

    let workspace = Workspace::open("project-budget", "root-budget", root).expect("open workspace");
    let runtime = tokio::runtime::Runtime::new().expect("create tokio runtime");

    let warmup = runtime.block_on(status(&workspace)).expect("warmup status");
    assert_eq!(warmup.state, "repository");
    assert_eq!(warmup.changes.len(), 8);

    let iterations = 15;
    let mut samples_ms = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let started = Instant::now();
        let projected = runtime
            .block_on(status(&workspace))
            .expect("refresh status");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(projected.state, "repository");
        assert_eq!(projected.changes.len(), 8);
        samples_ms.push(elapsed_ms);
    }

    let p95_ms = percentile_95(&samples_ms);
    assert!(
        p95_ms <= budget_ms,
        "gitStatusP95Ms budget exceeded: p95={p95_ms:.2}ms > budget={budget_ms:.2}ms (samples={samples_ms:?})"
    );
}
