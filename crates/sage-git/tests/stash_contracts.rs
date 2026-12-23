//! Stashes come back whole, and none is ever lost.

use std::{fs, path::Path};

use sage_core::error::{AppError, AppResult};
use sage_git::stash::{
    Stash, StashApplied, apply_stash, drop_stash, list_stashes, pop_stash, save_stash,
};
use sage_test_support::{
    factories::{fixture_git_stdout as git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

struct Repository {
    dir: TestTempDir,
    workspace: Workspace,
    runtime: tokio::runtime::Runtime,
}

impl Repository {
    fn new() -> Self {
        let dir = TestTempDir::new("sage-git-stash");
        init_fixture_git_repo(dir.path());
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        fs::write(dir.path().join("b.txt"), "one\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "seed"]);
        Self {
            workspace: Workspace::open("project", "root", dir.path()).unwrap(),
            runtime: tokio::runtime::Runtime::new().unwrap(),
            dir,
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.root().join(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root().join(name)).unwrap()
    }

    fn status(&self) -> String {
        git_stdout(self.root(), &["status", "--short"])
    }

    fn save(&self, message: Option<&str>, untracked: bool) -> AppResult<()> {
        self.runtime
            .block_on(save_stash(&self.workspace, message, untracked))
    }

    fn list(&self) -> Vec<Stash> {
        self.runtime
            .block_on(list_stashes(&self.workspace))
            .unwrap()
            .stashes
    }

    fn pop(&self, oid: &str) -> AppResult<StashApplied> {
        self.runtime.block_on(pop_stash(&self.workspace, oid))
    }
}

fn refusal<T: std::fmt::Debug>(result: AppResult<T>) -> String {
    match result {
        Err(AppError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn staged_unstaged_and_new_files_come_back_as_they_were() {
    let repository = Repository::new();
    git(repository.root(), &["config", "--unset", "user.name"]);
    git(repository.root(), &["config", "--unset", "user.email"]);
    repository.write("a.txt", "staged\n");
    git(repository.root(), &["add", "a.txt"]);
    repository.write("b.txt", "unstaged\n");
    fs::create_dir(repository.root().join("neu")).unwrap();
    repository.write("neu/größe 日本.txt", "new\n");
    let before = repository.status();

    repository.save(Some("-m früh\nsecond line"), true).unwrap();
    assert_eq!(repository.status(), "");
    assert!(!repository.root().join("neu").exists());
    let stashes = repository.list();
    assert_eq!(stashes.len(), 1);
    assert!(
        stashes[0].message.contains("-m früh"),
        "{}",
        stashes[0].message
    );
    assert!(stashes[0].created_at > 0);

    assert_eq!(
        repository.pop(&stashes[0].oid).unwrap(),
        StashApplied::Complete
    );
    assert_eq!(repository.status(), before);
    assert_eq!(repository.read("neu/größe 日本.txt"), "new\n");
    assert!(repository.list().is_empty());
}

#[test]
fn new_files_stay_unless_asked_for_and_nothing_to_stash_is_said() {
    let repository = Repository::new();
    repository.write("new.txt", "new\n");
    let message = refusal(repository.save(None, false));
    assert!(message.contains("nothing to stash"), "{message}");
    repository.write("a.txt", "two\n");
    repository.save(None, false).unwrap();
    assert_eq!(repository.read("new.txt"), "new\n");
    assert_eq!(repository.list().len(), 1);
    refusal(repository.save(None, false));
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn a_pop_that_cannot_finish_keeps_the_stash() {
    let repository = Repository::new();
    repository.write("a.txt", "stashed\n");
    repository.save(None, false).unwrap();
    let oid = repository.list().remove(0).oid;

    repository.write("a.txt", "mine\n");
    let message = refusal(repository.pop(&oid));
    assert!(message.contains("stash is kept"), "{message}");
    assert_eq!(repository.read("a.txt"), "mine\n");
    assert_eq!(repository.list().len(), 1);

    git(repository.root(), &["commit", "-qam", "mine"]);
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Conflicts);
    assert!(repository.read("a.txt").contains("stashed"));
    assert_eq!(repository.list().len(), 1);
    refusal(repository.pop(&oid));
    refusal(repository.save(None, false));
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn staged_changes_that_no_longer_fit_come_back_unstaged_and_keep_the_stash() {
    let repository = Repository::new();
    repository.write("a.txt", "staged\n");
    git(repository.root(), &["add", "a.txt"]);
    repository.write("a.txt", "one\n");
    repository.write("b.txt", "two\n");
    repository.save(None, false).unwrap();
    repository.write("a.txt", "moved on\n");
    git(repository.root(), &["commit", "-qam", "moved on"]);
    let oid = repository.list().remove(0).oid;
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::NotStaged);
    assert_eq!(repository.read("b.txt"), "two\n");
    assert_eq!(repository.read("a.txt"), "moved on\n");
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn a_new_file_in_the_way_stops_the_pop_before_it_starts() {
    let repository = Repository::new();
    repository.write("a.txt", "two\n");
    repository.write("new.txt", "stashed\n");
    repository.save(None, true).unwrap();
    repository.write("new.txt", "mine\n");
    let oid = repository.list().remove(0).oid;
    let message = refusal(repository.pop(&oid));
    assert!(message.contains("new.txt"), "{message}");
    assert_eq!(repository.read("a.txt"), "one\n");
    assert_eq!(repository.read("new.txt"), "mine\n");
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn a_stash_is_found_by_its_commit_after_others_come_and_go() {
    let repository = Repository::new();
    for content in ["first\n", "second\n", "third\n"] {
        repository.write("a.txt", content);
        repository.save(Some(content), false).unwrap();
    }
    let stashes = repository.list();
    let run = |work| repository.runtime.block_on(work);
    run(drop_stash(&repository.workspace, &stashes[0].oid)).unwrap();
    let message = refusal(
        repository
            .runtime
            .block_on(apply_stash(&repository.workspace, &stashes[0].oid)),
    );
    assert!(message.contains("no longer exists"), "{message}");
    assert_eq!(
        repository
            .runtime
            .block_on(apply_stash(&repository.workspace, &stashes[2].oid))
            .unwrap(),
        StashApplied::Complete
    );
    assert_eq!(repository.read("a.txt"), "first\n");
    assert_eq!(repository.list(), stashes[1..]);
}

#[test]
fn hooks_never_run_and_the_git_config_stays_the_same() {
    let repository = Repository::new();
    let hooks = repository.root().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    for name in ["post-checkout", "post-index-change", "pre-commit"] {
        let hook = hooks.join(name);
        fs::write(&hook, "#!/bin/sh\ntouch hook-ran\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let config = repository.read(".git/config");
    repository.write("a.txt", "two\n");
    repository.save(None, true).unwrap();
    repository.pop(&repository.list()[0].oid).unwrap();
    assert!(!repository.root().join("hook-ran").exists());
    assert_eq!(repository.read(".git/config"), config);
}
