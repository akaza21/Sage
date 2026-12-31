use std::fs;

use sage_git::{
    branch_create::switch_to_new_branch, checkout::checkout_listed_local_branch,
    delete_merged_branch, list_branches_by_last_commit, list_local_branches, status,
};
use sage_test_support::temp_dir::TestTempDir as TempDir;
use sage_workspace::Workspace;

use crate::support::{git as run_fixture_git, init as init_fixture_git_repo};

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
