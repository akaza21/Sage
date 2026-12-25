use std::fs;

use sage_test_support::temp_dir::TestTempDir;

use super::*;
use crate::{
    process::GitCommandCounts,
    test_fixture::{commit_file, git, init},
};

#[test]
fn a_stash_that_moved_before_the_drop_is_put_back_with_its_name() {
    let dir = TestTempDir::new("sage-git-stash-moved");
    init(&dir);
    let file = dir.join("a.txt");
    commit_file(&dir, "a.txt", "seed\n");
    for name in ["wanted", "added meanwhile"] {
        fs::write(&file, name).unwrap();
        git(&dir, &["stash", "push", "-q", "-m", name]);
    }
    let workspace = Workspace::open("project", "root", &dir).unwrap();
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
        init(&dir);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "seed"]);
        let add = |kind: &str| {
            fs::create_dir(dir.join(kind)).unwrap();
            for file in 0..files {
                fs::write(dir.join(format!("{kind}/{file}")), "new\n").unwrap();
            }
        };
        add("staged");
        git(&dir, &["add", "."]);
        add("untracked");
        let workspace = Workspace::open("project", "root", &dir).unwrap();
        let programs = GitCommandCounts::observe(workspace.root());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            save_stash(&workspace, None, true).await.unwrap();
            assert!(!dir.join("staged").exists());
            let stashes = list_stashes(&workspace).await.unwrap().stashes;
            let popped = pop_stash(&workspace, &stashes[0].oid).await;
            assert_eq!(popped.unwrap(), StashApplied::Complete);
        });
        for kind in ["staged", "untracked"] {
            assert_eq!(fs::read_dir(dir.join(kind)).unwrap().count(), files);
        }
        programs.total()
    };
    assert_eq!(programs_for(400), programs_for(1));
}
