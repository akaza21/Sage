use std::{fs, time::Instant};

use sage_git::status;
use sage_test_support::{
    factories::{init_fixture_git_repo, percentile_95, read_runtime_budget_ms, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

#[test]
fn git_status_refresh_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms(env!("CARGO_MANIFEST_DIR"), "gitStatusP95Ms");
    let fixture = TempDir::new("sage-git-status-budget");
    let root = fixture.path();

    init_fixture_git_repo(root);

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

    let iterations = 20;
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
