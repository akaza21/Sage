use std::{fs, io::Write, time::Instant};

use sage_git::{
    branch_create::switch_to_new_branch, checkout::checkout_listed_local_branch,
    delete_merged_branch, list_branches_by_last_commit, list_local_branches, status,
};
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

#[test]
fn local_branch_list_create_and_checkout_contract() {
    let fixture = TempDir::new("sage-git-branches");
    let root = fixture.path();
    init_fixture_git_repo(root);
    let git = |args: &[&str]| run_fixture_git(root, args);
    fs::write(root.join("README.md"), "seed\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "seed"]);

    let workspace = Workspace::open("proj-br", "root-br", root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let names = || {
        let listed = runtime.block_on(list_local_branches(&workspace)).unwrap();
        listed.names
    };
    let current = || runtime.block_on(status(&workspace)).unwrap().branch;
    let create = |name, from| runtime.block_on(switch_to_new_branch(&workspace, name, from));
    assert_eq!(names(), ["main"]);
    create("feat/switcher", None).unwrap();
    assert_eq!(current().as_deref(), Some("feat/switcher"));
    assert_eq!(names(), ["feat/switcher", "main"]);

    git(&["commit", "-q", "--allow-empty", "-m", "ahead"]);
    create("from-main", Some("main")).unwrap();
    let details = runtime.block_on(list_branches_by_last_commit(&workspace));
    let details = details.unwrap();
    let named = |name: &str| details.iter().find(|branch| branch.name == name).unwrap();
    assert!(named("from-main").is_current);
    assert_eq!(named("from-main").short_sha, named("main").short_sha);

    let checkout = checkout_listed_local_branch(&workspace, "main");
    runtime.block_on(checkout).unwrap();
    let delete = |name| runtime.block_on(delete_merged_branch(&workspace, name));
    assert!(delete("feat/switcher").is_err());
    delete("from-main").unwrap();
    assert_eq!(names(), ["feat/switcher", "main"]);

    let heads = root.join(".git/refs/heads");
    for index in 0..500 {
        fs::copy(heads.join("main"), heads.join(format!("b{index}"))).unwrap();
    }
    create("zz-beyond-the-list", Some("feat/switcher")).unwrap();
    assert_eq!(current().as_deref(), Some("zz-beyond-the-list"));

    git(&["switch", "-q", "feat/switcher"]);
    fs::write(root.join("clash.txt"), "committed").unwrap();
    git(&["add", "clash.txt"]);
    git(&["commit", "-qm", "clash"]);
    git(&["switch", "-q", "main"]);
    fs::write(root.join("clash.txt"), "mine").unwrap();
    let refused = |name, from| {
        let error = create(name, from).unwrap_err();
        sage_git::public_error::create_branch(&error)
    };
    let clashing = refused("clashing", Some("feat/switcher"));
    assert!(
        clashing.contains("don't fit on “feat/switcher”"),
        "{clashing}"
    );
    fs::write(root.join(".git/HEAD.lock"), "").unwrap();
    let locked = refused("locked", None);
    assert!(
        locked.contains("is there, but Git could not open it"),
        "{locked}"
    );
    fs::remove_file(root.join(".git/HEAD.lock")).unwrap();
    assert!(create("bad..branch", None).is_err());
    assert_eq!(current().as_deref(), Some("main"));
    assert!(!heads.join("clashing").exists());
}
