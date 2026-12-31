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
    let measured = || {
        let started = Instant::now();
        let projected = runtime.block_on(status(&workspace)).unwrap();
        assert_eq!(projected.changes.len(), EXPECTED_CHANGES);
        started.elapsed().as_secs_f64() * 1000.0
    };
    measured();
    let samples_ms = (0..20).map(|_| measured()).collect::<Vec<_>>();
    let p95_ms = percentile_95(&samples_ms);
    let report = format!("git_status_budget p95_ms={p95_ms:.2} budget_ms={budget_ms:.2}");
    let _ = writeln!(std::io::stdout().lock(), "{report}");
    assert!(p95_ms <= budget_ms, "{report} samples={samples_ms:?}");
}
