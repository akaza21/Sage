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
    let git_args = "--no-optional-locks status --porcelain=v2 --untracked-files=all";
    let plain_git = || run_fixture_git(root, &git_args.split(' ').collect::<Vec<_>>());
    let sage = || {
        let projected = runtime.block_on(status(&workspace)).unwrap();
        assert_eq!(projected.changes.len(), EXPECTED_CHANGES);
    };
    sage();
    let mut git_ms = vec![milliseconds(&plain_git)];
    let mut sage_ms = Vec::new();
    for _ in 0..20 {
        sage_ms.push(milliseconds(&sage));
        git_ms.push(milliseconds(&plain_git));
    }
    let mut sorted_git_ms = git_ms.clone();
    sorted_git_ms.sort_by(f64::total_cmp);
    let calm_git_ms = sorted_git_ms[git_ms.len() / 4];
    let without_other_load = sage_ms
        .iter()
        .zip(git_ms.windows(2))
        .map(|(sage, git)| sage * (calm_git_ms / git[0].max(git[1])).min(1.0))
        .collect::<Vec<_>>();
    let p95_ms = percentile_95(&without_other_load);
    let report = format!("git_status_budget p95_ms={p95_ms:.2} budget_ms={budget_ms:.2}");
    let _ = writeln!(std::io::stdout().lock(), "{report}");
    assert!(
        p95_ms <= budget_ms,
        "{report} sage={sage_ms:.0?} plain_git={git_ms:.0?}"
    );
}
