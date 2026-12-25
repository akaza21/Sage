//! Stashes come back whole, and none is ever lost.

use std::{fs, path::Path};

use sage_core::error::AppResult;
use sage_domain::file_operations::GitFileMutationAction::{KeepOurs, KeepTheirs, MarkResolved};
use sage_git::conflict::needs_question;
use sage_git::mutation::mutate_file;
use sage_git::stash::{
    Stash, StashApplied, apply_stash, drop_stash, list_stashes, pop_stash, save_stash,
};

use crate::support::{Repository, git, refusal, resource};

fn repository() -> Repository {
    Repository::with(&[("a.txt", b"one\n"), ("b.txt", b"one\n")])
}

impl Repository {
    fn save(&self, message: Option<&str>, untracked: bool) -> AppResult<()> {
        self.run(save_stash(&self.workspace, message, untracked))
    }

    fn list(&self) -> Vec<Stash> {
        self.run(list_stashes(&self.workspace)).unwrap().stashes
    }

    fn save_new(&self, untracked: bool) -> String {
        self.save(None, untracked).unwrap();
        self.list().remove(0).oid
    }

    fn pop(&self, oid: &str) -> AppResult<StashApplied> {
        self.run(pop_stash(&self.workspace, oid))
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

#[test]
fn staged_unstaged_and_new_files_come_back_as_they_were() {
    let repository = repository();
    repository.git(&["config", "--unset", "user.name"]);
    repository.git(&["config", "--unset", "user.email"]);
    repository.write("a.txt", "staged\n");
    repository.git(&["add", "a.txt"]);
    repository.write("b.txt", "unstaged\n");
    fs::create_dir(repository.path("neu")).unwrap();
    repository.write("neu/größe 日本.txt", "new\n");
    let before = repository.status();

    repository.save(Some("-m früh\nsecond line"), true).unwrap();
    assert_eq!(repository.status(), "");
    assert!(!repository.path("neu").exists());
    let stashes = repository.list();
    assert_eq!(stashes.len(), 1);
    let message = &stashes[0].message;
    assert!(message.contains("-m früh"), "{message}");
    assert!(stashes[0].created_at > 0);

    let popped = repository.pop(&stashes[0].oid).unwrap();
    assert_eq!(popped, StashApplied::Complete);
    assert_eq!(repository.status(), before);
    assert_eq!(repository.read("neu/größe 日本.txt"), "new\n");
    assert!(repository.list().is_empty());
}

#[test]
fn new_files_stay_unless_asked_for_and_nothing_to_stash_is_said() {
    let repository = repository();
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
    let repository = repository();
    repository.write("a.txt", "stashed\n");
    let oid = repository.save_new(false);

    repository.write("a.txt", "mine\n");
    let message = refusal(repository.pop(&oid));
    assert!(message.contains("stash is kept"), "{message}");
    assert_eq!(repository.read("a.txt"), "mine\n");
    assert_eq!(repository.list().len(), 1);

    repository.git(&["commit", "-qam", "mine"]);
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Conflicts);
    assert!(repository.read("a.txt").contains("stashed"));
    assert_eq!(repository.list().len(), 1);
    refusal(repository.pop(&oid));
    refusal(repository.save(None, false));
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn a_conflict_from_a_stash_is_solved_by_hand_or_with_one_side() {
    let repository = repository();
    let names = ["a.txt", "b.txt", "kept.txt", "gone.txt"];
    for name in names {
        repository.write(name, "one\n");
    }
    repository.commit("more");
    for name in names {
        repository.write(name, "stashed\n");
    }
    repository.save(None, false).unwrap();
    for name in names {
        repository.write(name, "mine\n");
    }
    repository.git(&["rm", "-qf", "gone.txt"]);
    repository.git(&["commit", "-qam", "mine"]);
    let oid = repository.list().remove(0).oid;
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Conflicts);

    let asks = |name: &str, action| {
        let file = resource(name);
        let asks = needs_question(&repository.workspace, &file, action);
        repository.run(asks).unwrap()
    };
    let resolve = |name: &str, action| {
        let file = resource(name);
        let done = mutate_file(&repository.workspace, &file, action);
        repository.run(done).unwrap();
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
    let repository = repository();
    repository.write("a.txt", "staged\n");
    repository.git(&["add", "a.txt"]);
    repository.write("a.txt", "one\n");
    repository.write("b.txt", "two\n");
    repository.save(None, false).unwrap();
    repository.write("a.txt", "moved on\n");
    repository.git(&["commit", "-qam", "moved on"]);
    let oid = repository.list().remove(0).oid;
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::NotStaged);
    assert_eq!(repository.read("b.txt"), "two\n");
    assert_eq!(repository.read("a.txt"), "moved on\n");
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn a_refused_pop_leaves_the_index_and_the_folder_alone() {
    let repository = repository();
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
        let oid = repository.save_new(true);
        block(root);
        let index = || repository.git(&["ls-files", "--stage", "--debug"]);
        let (files, before) = (snapshot(root), index());
        if expected.is_empty() {
            assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
        } else {
            let message = refusal(repository.pop(&oid));
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("stash is kept"), "{message}");
            assert_eq!(snapshot(root), files);
            assert_eq!(index(), before);
        }
        git(root, &["reset", "-q", "--hard"]);
        git(root, &["clean", "-fdq"]);
        git(root, &["stash", "clear"]);
    }
}

#[test]
fn a_file_that_became_a_folder_and_back_comes_out_of_the_stash() {
    let repository = repository();
    let root = repository.root();
    fs::remove_file(root.join("a.txt")).unwrap();
    fs::create_dir(root.join("a.txt")).unwrap();
    repository.write("a.txt/inside", "folder\n");
    git(root, &["add", "-A"]);
    let oid = repository.save_new(false);
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
    assert_eq!(repository.read("a.txt/inside"), "folder\n");
    git(root, &["commit", "-qam", "folder"]);

    fs::remove_dir_all(root.join("a.txt")).unwrap();
    repository.write("a.txt", "file\n");
    git(root, &["add", "-A"]);
    let oid = repository.save_new(false);
    repository.write("a.txt/mine", "mine\n");
    let message = refusal(repository.pop(&oid));
    assert!(message.contains("a.txt already exists"), "{message}");
    fs::remove_file(root.join("a.txt/mine")).unwrap();
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::Complete);
    assert_eq!(repository.read("a.txt"), "file\n");
}

#[test]
fn a_pop_that_cannot_drop_says_the_changes_are_back() {
    let repository = repository();
    repository.write("a.txt", "stashed\n");
    let oid = repository.save_new(false);
    let lock = repository.path(".git/refs/stash.lock");
    fs::write(&lock, "").unwrap();
    assert_eq!(repository.pop(&oid).unwrap(), StashApplied::StillListed);
    assert_eq!(repository.read("a.txt"), "stashed\n");
    assert_eq!(repository.list().len(), 1);
}

#[test]
fn the_same_changes_can_be_saved_again_at_once() {
    let repository = repository();
    for _ in 0..4 {
        repository.write("a.txt", "again\n");
        repository.save(Some("again"), false).unwrap();
        assert_eq!(repository.read("a.txt"), "one\n");
        assert_eq!(repository.list()[0].message, "On main: again");
    }
}

#[test]
fn stashing_needs_a_first_commit() {
    let repository = Repository::unborn();
    repository.write("a.txt", "one\n");
    let message = refusal(repository.save(None, true));
    assert!(message.contains("first commit"), "{message}");
}

#[test]
fn a_stash_is_found_by_its_commit_after_others_come_and_go() {
    let repository = repository();
    for content in ["first\n", "second\n", "third\n"] {
        repository.write("a.txt", content);
        repository.save(Some(content), false).unwrap();
    }
    let stashes = repository.list();
    let apply = |oid: &str| repository.run(apply_stash(&repository.workspace, oid));
    repository
        .run(drop_stash(&repository.workspace, &stashes[0].oid))
        .unwrap();
    let message = refusal(apply(&stashes[0].oid));
    assert!(message.contains("no longer exists"), "{message}");
    assert_eq!(apply(&stashes[2].oid).unwrap(), StashApplied::Complete);
    assert_eq!(repository.read("a.txt"), "first\n");
    assert_eq!(repository.list(), stashes[1..]);
}

#[test]
fn hooks_never_run_and_the_git_config_stays_the_same() {
    let repository = repository();
    let hooks = repository.path(".git/hooks");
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
    assert!(!repository.path("hook-ran").exists());
    assert_eq!(repository.read(".git/config"), config);
}
