use std::{fs, io::Write, time::Instant};

use sage_git::status;
use sage_test_support::{
    factories::{init_fixture_git_repo, percentile_95, read_runtime_budget_ms, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;
const PACKAGES: usize = 50;
const SUBDIRS_PER_PACKAGE: usize = 5;
const FILES_PER_SUBDIR: usize = 10;
const MODIFIED_SUBDIRS_PER_PACKAGE: usize = 3;
const STAGED_FILES: usize = 25;
const UNTRACKED_FILES: usize = PACKAGES;
const EXPECTED_COMMITTED_FILES: usize = PACKAGES * SUBDIRS_PER_PACKAGE * FILES_PER_SUBDIR;
const EXPECTED_MODIFIED_FILES: usize = PACKAGES * MODIFIED_SUBDIRS_PER_PACKAGE;
const EXPECTED_CHANGES: usize = EXPECTED_MODIFIED_FILES + UNTRACKED_FILES;

#[test]
fn git_status_refresh_p95_stays_within_budget() {
    let budget_ms = read_runtime_budget_ms(env!("CARGO_MANIFEST_DIR"), "gitStatusP95Ms");
    let fixture = TempDir::new("sage-git-status-budget");
    let root = fixture.path();

    init_fixture_git_repo(root);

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
    let new_files = warmup.changes.iter();
    let one_line = new_files.filter(|change| change.worktree_status == "untracked");
    assert!(
        one_line
            .map(|change| change.additions)
            .all(|lines| lines == Some(1))
    );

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

#[test]
fn local_branch_list_create_and_checkout_contract() {
    let fixture = TempDir::new("sage-git-branches");
    let root = fixture.path();
    init_fixture_git_repo(root);
    fs::write(root.join("README.md"), "seed\n").expect("write seed");
    run_fixture_git(root, &["add", "."]);
    run_fixture_git(root, &["commit", "-q", "-m", "seed"]);

    let workspace = Workspace::open("proj-br", "root-br", root).expect("open workspace");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");

    let initial = runtime
        .block_on(sage_git::list_local_branches(&workspace))
        .expect("list initial branches");
    let default_branch = runtime
        .block_on(status(&workspace))
        .expect("initial status")
        .branch
        .expect("default current branch");
    assert!(initial.names.contains(&default_branch));
    assert!(!initial.truncated);

    runtime
        .block_on(sage_git::branch_create::switch_to_new_branch(
            &workspace,
            "feat/branch-switcher",
            None,
        ))
        .expect("create feature branch");
    let after = runtime
        .block_on(sage_git::list_local_branches(&workspace))
        .expect("list after checkout");
    let after_status = runtime.block_on(status(&workspace)).expect("after status");
    assert_eq!(after_status.branch.as_deref(), Some("feat/branch-switcher"));
    assert!(after.names.iter().any(|n| n == &default_branch));
    assert!(after.names.iter().any(|n| n == "feat/branch-switcher"));

    run_fixture_git(root, &["commit", "-q", "--allow-empty", "-m", "ahead"]);
    runtime
        .block_on(sage_git::branch_create::switch_to_new_branch(
            &workspace,
            "from-default",
            Some(&default_branch),
        ))
        .expect("create a branch from another one");
    let details = runtime
        .block_on(sage_git::list_branches_by_last_commit(&workspace))
        .expect("list branches with details");
    let named = |name: &str| details.iter().find(|branch| branch.name == name).unwrap();
    assert!(named("from-default").is_current);
    assert_eq!(
        named("from-default").short_sha,
        named(&default_branch).short_sha
    );

    runtime
        .block_on(sage_git::checkout::checkout_listed_local_branch(
            &workspace,
            &default_branch,
        ))
        .expect("checkout default branch");
    let delete = |name| runtime.block_on(sage_git::delete_merged_branch(&workspace, name));
    assert!(delete("feat/branch-switcher").is_err());
    delete("from-default").expect("delete a merged branch");
    let left = runtime
        .block_on(sage_git::list_local_branches(&workspace))
        .expect("list after delete");
    assert_eq!(
        left.names,
        ["feat/branch-switcher", default_branch.as_str()]
    );

    let heads = root.join(".git/refs/heads");
    for index in 0..500 {
        fs::copy(heads.join(&default_branch), heads.join(format!("b{index}"))).expect("branch");
    }
    runtime
        .block_on(sage_git::branch_create::switch_to_new_branch(
            &workspace,
            "zz-beyond-the-list",
            Some("feat/branch-switcher"),
        ))
        .expect("create a branch from one beyond the listed ones");

    let current = || runtime.block_on(status(&workspace)).unwrap().branch;
    assert_eq!(current().as_deref(), Some("zz-beyond-the-list"));

    let create = |name, from| {
        let made = sage_git::branch_create::switch_to_new_branch(&workspace, name, from);
        let error = runtime.block_on(made).unwrap_err();
        sage_git::public_error::create_branch(&error)
    };
    run_fixture_git(root, &["switch", "-q", "feat/branch-switcher"]);
    fs::write(root.join("clash.txt"), "committed").unwrap();
    run_fixture_git(root, &["add", "clash.txt"]);
    run_fixture_git(root, &["commit", "-qm", "clash"]);
    run_fixture_git(root, &["switch", "-q", &default_branch]);
    fs::write(root.join("clash.txt"), "mine").unwrap();
    let refused = create("clashing", Some("feat/branch-switcher"));
    assert!(
        refused.contains("don't fit on “feat/branch-switcher”"),
        "{refused}"
    );
    fs::write(root.join(".git/HEAD.lock"), "").unwrap();
    let locked = create("locked", None);
    assert!(
        locked.contains("is there, but Git could not open it"),
        "{locked}"
    );
    fs::remove_file(root.join(".git/HEAD.lock")).unwrap();
    assert_eq!(current(), Some(default_branch));
    assert!(!heads.join("clashing").exists());

    // Invalid ref name must fail closed without mutating HEAD.
    assert!(
        runtime
            .block_on(sage_git::branch_create::switch_to_new_branch(
                &workspace,
                "bad..branch",
                None,
            ))
            .is_err()
    );
}
