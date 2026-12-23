//! Stashes come back whole, and none is ever lost.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use sage_core::error::{AppError, AppResult};
use sage_domain::file_operations::GitFileMutationAction::{KeepOurs, KeepTheirs, MarkResolved};
use sage_git::conflict::needs_question;
use sage_git::mutation::mutate_file;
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

fn snapshot(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            if name == ".git" {
                continue;
            }
            files.push((name, fs::read(&path).ok()));
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    files.sort();
    files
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
fn a_conflict_from_a_stash_is_solved_by_hand_or_with_one_side() {
    let repository = Repository::new();
    let names = ["a.txt", "b.txt", "kept.txt", "gone.txt"];
    for name in names {
        repository.write(name, "one\n");
    }
    git(repository.root(), &["add", "."]);
    git(repository.root(), &["commit", "-qm", "more"]);
    for name in names {
        repository.write(name, "stashed\n");
    }
    repository.save(None, false).unwrap();
    for name in names {
        repository.write(name, "mine\n");
    }
    git(repository.root(), &["rm", "-qf", "gone.txt"]);
    git(repository.root(), &["commit", "-qam", "mine"]);
    let oid = repository.list().remove(0).oid;
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Conflicts);

    let asks = |name: &str, action| {
        let file = repository.workspace.resource(name).unwrap();
        let asks = needs_question(&repository.workspace, &file, action);
        repository.runtime.block_on(asks).unwrap()
    };
    let resolve = |name: &str, action| {
        let file = repository.workspace.resource(name).unwrap();
        let done = mutate_file(&repository.workspace, &file, action);
        repository.runtime.block_on(done).unwrap();
    };
    assert!(asks("a.txt", MarkResolved), "the marks are still there");
    assert!(!asks("a.txt", KeepTheirs), "nobody changed it");
    repository.write("a.txt", "both\n");
    assert!(!asks("a.txt", MarkResolved));
    assert!(asks("a.txt", KeepOurs), "this text is only in the file");
    resolve("a.txt", MarkResolved);
    resolve("b.txt", KeepTheirs);
    resolve("kept.txt", KeepOurs);
    resolve("gone.txt", KeepOurs);
    assert_eq!(repository.read("a.txt"), "both\n");
    assert_eq!(repository.read("b.txt"), "stashed\n");
    assert_eq!(repository.status(), "M  a.txt\nM  b.txt\n");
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
fn a_refused_pop_leaves_the_index_and_the_folder_alone() {
    let repository = Repository::new();
    let root = repository.root();
    let nothing: fn(&Path) = |_| {};
    let staged: fn(&Path) = |root| {
        fs::write(root.join("b.txt"), "staged\n").unwrap();
        git(root, &["add", "b.txt"]);
        fs::write(root.join("b.txt"), "later\n").unwrap();
    };
    let announced: fn(&Path) = |root| {
        fs::write(root.join("mine.txt"), "mine\n").unwrap();
        git(root, &["add", "--intent-to-add", "mine.txt"]);
    };
    let edited: fn(&Path) = |root| fs::write(root.join("a.txt"), "mine\n").unwrap();
    let file_for_folder: fn(&Path) = |root| fs::write(root.join("d"), "mine\n").unwrap();
    let added_file: fn(&Path) = |root| {
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/new.txt"), "mine\n").unwrap();
    };
    for (stage_the_new_file, block, expected) in [
        (false, staged, "staged changes"),
        (false, announced, "staged changes"),
        (false, edited, "a.txt"),
        (false, file_for_folder, "d already exists"),
        (false, added_file, "d/new.txt already exists"),
        (true, file_for_folder, "d already exists"),
        (true, added_file, "d/new.txt already exists"),
        (true, nothing, ""),
    ] {
        repository.write("a.txt", "stashed\n");
        fs::create_dir(root.join("d")).unwrap();
        repository.write("d/new.txt", "stashed\n");
        if stage_the_new_file {
            git(root, &["add", "d/new.txt"]);
        }
        repository.save(None, true).unwrap();
        block(root);
        let index = || {
            git_stdout(
                root,
                &["ls-files", "--stage", "--debug", "d", "a.txt", "b.txt"],
            )
        };
        let (files, before) = (snapshot(root), index());
        let oid = repository.list().remove(0).oid;
        if expected.is_empty() {
            assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
        } else {
            for _ in 0..2 {
                let message = refusal(repository.pop(&oid));
                assert!(message.contains(expected), "{message}");
                assert!(message.contains("stash is kept"), "{message}");
                assert_eq!(snapshot(root), files);
                assert_eq!(index(), before);
            }
        }
        git(root, &["reset", "-q", "--hard"]);
        git(root, &["clean", "-fdq"]);
        git(root, &["stash", "clear"]);
    }
}

#[test]
fn a_file_that_became_a_folder_and_back_comes_out_of_the_stash() {
    let repository = Repository::new();
    let root = repository.root();
    fs::remove_file(root.join("a.txt")).unwrap();
    fs::create_dir(root.join("a.txt")).unwrap();
    repository.write("a.txt/inside", "folder\n");
    git(root, &["add", "-A"]);
    repository.save(None, false).unwrap();
    let oid = repository.list().remove(0).oid;
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
    assert_eq!(repository.read("a.txt/inside"), "folder\n");
    git(root, &["commit", "-qam", "folder"]);

    fs::remove_dir_all(root.join("a.txt")).unwrap();
    repository.write("a.txt", "file\n");
    git(root, &["add", "-A"]);
    repository.save(None, false).unwrap();
    let oid = repository.list().remove(0).oid;
    repository.write("a.txt/mine", "mine\n");
    let message = refusal(repository.pop(&oid));
    assert!(message.contains("a.txt already exists"), "{message}");
    fs::remove_file(root.join("a.txt/mine")).unwrap();
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
    assert_eq!(repository.read("a.txt"), "file\n");
}

#[test]
fn a_pop_that_cannot_drop_says_the_changes_are_back() {
    let repository = Repository::new();
    repository.write("a.txt", "stashed\n");
    repository.save(None, false).unwrap();
    let oid = repository.list().remove(0).oid;
    let lock = repository.root().join(".git/refs/stash.lock");
    fs::write(&lock, "").unwrap();
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::StillListed);
    assert_eq!(repository.read("a.txt"), "stashed\n");
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn the_same_changes_can_be_saved_again_at_once() {
    let repository = Repository::new();
    for _ in 0..4 {
        repository.write("a.txt", "again\n");
        repository.save(Some("again"), false).unwrap();
        assert_eq!(repository.read("a.txt"), "one\n");
        assert_eq!(repository.list()[0].message, "On main: again");
    }
    let message = refusal(repository.save(None, false));
    assert!(message.contains("nothing to stash"), "{message}");
}

#[test]
fn a_stash_with_very_many_new_files_comes_back_quickly() {
    let repository = Repository::new();
    let root = repository.root();
    for folder in 0..200 {
        let folder = root.join(format!("d{folder}"));
        fs::create_dir(&folder).unwrap();
        for file in 0..100 {
            fs::write(folder.join(file.to_string()), "new\n").unwrap();
        }
    }
    git(root, &["add", "."]);
    repository.save(None, false).unwrap();
    let oid = repository.list().remove(0).oid;
    let started = Instant::now();
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
    let took = started.elapsed();
    println!("pop took {took:?}");
    assert!(took < Duration::from_secs(6), "{took:?}");
    assert_eq!(repository.read("d199/99"), "new\n");
}

#[test]
fn stashing_needs_a_first_commit() {
    let dir = TestTempDir::new("sage-git-stash-unborn");
    git(dir.path(), &["init", "-q"]);
    fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    let workspace = Workspace::open("project", "root", dir.path()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let message = refusal(runtime.block_on(save_stash(&workspace, None, true)));
    assert!(message.contains("first commit"), "{message}");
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
