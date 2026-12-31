use std::{fs, io::Write, time::Instant};

use sage_git::status;
use sage_test_support::{
    factories::{init_fixture_git_repo, percentile_95, read_runtime_budget_ms, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

const PACKAGES: usize = 50;
const FOLDERS_PER_PACKAGE: usize = 5;
const FILES_PER_FOLDER: usize = 10;
const EXPECTED_CHANGES: usize = PACKAGES * 4;

#[test]
fn git_status_refresh_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms(env!("CARGO_MANIFEST_DIR"), "gitStatusP95Ms");
    let fixture = TempDir::new("sage-git-status-budget");
    let root = fixture.path();
    init_fixture_git_repo(root);
    let write = |package: usize, file: &str, value: usize| {
        let content = format!("pub fn entry() -> usize {{\n    {package} + {value}\n}}\n");
        fs::write(root.join(format!("packages/{package}/{file}")), content).unwrap();
    };
    for package in 0..PACKAGES {
        for folder in 0..FOLDERS_PER_PACKAGE {
            fs::create_dir_all(root.join(format!("packages/{package}/{folder}"))).unwrap();
            for file in 0..FILES_PER_FOLDER {
                write(package, &format!("{folder}/{file}.rs"), file);
            }
        }
    }
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "initial large fixture"]);
    for package in 0..PACKAGES {
        for folder in 0..3 {
            write(package, &format!("{folder}/0.rs"), 42);
        }
    }
    run_fixture_git(root, &["add", "packages/1", "packages/2"]);
    for package in 0..PACKAGES {
        write(package, "untracked.rs", 0);
    }

    let workspace = Workspace::open("project-budget", "root-budget", root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let milliseconds = |run: &dyn Fn()| {
        let started = Instant::now();
        run();
        started.elapsed().as_secs_f64() * 1000.0
    };
    let plain_git = || {
        run_fixture_git(
            root,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v2",
                "--untracked-files=all",
            ],
        );
    };
    let sage = || {
        let projected = runtime.block_on(status(&workspace)).unwrap();
        assert_eq!(projected.changes.len(), EXPECTED_CHANGES);
    };
    sage();
    let samples_ms = (0..20)
        .map(|_| (milliseconds(&plain_git), milliseconds(&sage)))
        .collect::<Vec<_>>();
    let undisturbed_git_ms = samples_ms
        .iter()
        .map(|(git, _)| *git)
        .fold(f64::MAX, f64::min);
    let without_other_load = samples_ms
        .iter()
        .map(|(git, sage)| sage * undisturbed_git_ms / git)
        .collect::<Vec<_>>();
    let p95_ms = percentile_95(&without_other_load);
    let report = format!("git_status_budget p95_ms={p95_ms:.2} budget_ms={budget_ms:.2}");
    let _ = writeln!(std::io::stdout().lock(), "{report}");
    assert!(
        p95_ms <= budget_ms,
        "{report} (plain Git, Sage)={samples_ms:.0?}"
    );
}
