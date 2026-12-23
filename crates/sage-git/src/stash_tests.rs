use std::fs;

use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};

use super::*;
use crate::process::GitCommandCounts;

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

#[test]
fn a_stash_with_many_files_starts_no_more_git_programs() {
    let programs_for = |files: usize| {
        let dir = TestTempDir::new("sage-git-stash-many");
        init_fixture_git_repo(dir.path());
        git(dir.path(), &["commit", "-q", "--allow-empty", "-m", "seed"]);
        let add = |kind: &str| {
            fs::create_dir(dir.path().join(kind)).unwrap();
            for file in 0..files {
                fs::write(dir.path().join(format!("{kind}/{file}")), "new\n").unwrap();
            }
        };
        add("staged");
        git(dir.path(), &["add", "."]);
        add("untracked");
        let workspace = Workspace::open("project", "root", dir.path()).unwrap();
        let programs = GitCommandCounts::observe(workspace.root());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            save_stash(&workspace, None, true).await.unwrap();
            assert!(!dir.path().join("staged").exists());
            let oid = list_stashes(&workspace).await.unwrap().stashes[0]
                .oid
                .clone();
            assert_eq!(
                pop_stash(&workspace, &oid).await.unwrap(),
                StashApplied::Complete
            );
        });
        for kind in ["staged", "untracked"] {
            assert_eq!(fs::read_dir(dir.path().join(kind)).unwrap().count(), files);
        }
        programs.total()
    };
    assert_eq!(programs_for(400), programs_for(1));
}
