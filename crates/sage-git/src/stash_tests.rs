use std::fs;

use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};

use super::*;

#[test]
fn a_stash_that_moved_before_the_drop_is_put_back_with_its_name() {
    let dir = TestTempDir::new("sage-git-stash-moved");
    init_fixture_git_repo(dir.path());
    let file = dir.path().join("a.txt");
    fs::write(&file, "seed\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "seed"]);
    for name in ["wanted", "added meanwhile"] {
        fs::write(&file, name).unwrap();
        git(dir.path(), &["stash", "push", "-q", "-m", name]);
    }
    let workspace = Workspace::open("project", "root", dir.path()).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let before = list_stashes(&workspace).await.unwrap();
        let refused = drop_at(&workspace, 0, &before.stashes[1].oid).await;
        assert!(matches!(refused, Err(AppError::InvalidRequest(_))));
        assert_eq!(list_stashes(&workspace).await.unwrap(), before);
    });
}
