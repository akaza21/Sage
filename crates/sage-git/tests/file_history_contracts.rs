use std::fs;

use sage_git::file_history::file_history;
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

#[test]
fn a_file_keeps_its_commits_after_a_rename() {
    let dir = TestTempDir::new("sage-file-history");
    let repo = dir.path();
    init_fixture_git_repo(repo);
    let workspace = Workspace::open("p", "r", repo).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let subjects = |path: &str, count: usize| -> Vec<String> {
        let commits = runtime.block_on(file_history(&workspace, path, count));
        let commits = commits.unwrap();
        assert!(
            commits
                .iter()
                .all(|it| it.authored_at > 0 && !it.author.is_empty())
        );
        commits.into_iter().map(|commit| commit.subject).collect()
    };
    assert!(subjects("old [1].ts", 9).is_empty());

    let commit = |message: &str| {
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", message]);
    };
    fs::write(repo.join("old [1].ts"), "one\ntwo\nthree\nfour\n").unwrap();
    commit("add the file");
    fs::write(repo.join("other.ts"), "else\n").unwrap();
    commit("another file");
    fs::rename(repo.join("old [1].ts"), repo.join("new.ts")).unwrap();
    git(repo, &["add", "-A"]);
    assert_eq!(subjects("new.ts", 9), ["add the file"]);
    commit("rename it");
    fs::write(repo.join("new.ts"), "one\ntwo\nthree\nfive\n").unwrap();
    commit("change it");

    assert_eq!(
        subjects("new.ts", 9),
        ["change it", "rename it", "add the file"]
    );
    assert_eq!(subjects("new.ts", 1), ["change it"]);
    assert!(subjects("missing.ts", 9).is_empty());
}
