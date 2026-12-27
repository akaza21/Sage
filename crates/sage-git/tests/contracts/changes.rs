//! `project_status` spends one `MAX_STATUS_CHANGES` budget across every root of a project,
//! and changes move through the index, the folder and `HEAD` also past that budget.

use std::fs;

use sage_domain::file_operations::GitFileMutationAction::{self, Discard, Stage, Unstage};
use sage_domain::resource::ResourceRef;
use sage_git::last_commit::{amend_last_commit, undo_last_commit};
use sage_git::public_error::{commit, pull, remote_transport};
use sage_git::pull::pull_fast_forward;
use sage_git::remote_transport::{push_listed_remote, sync_listed_remote};
use sage_git::{
    MAX_STATUS_CHANGES,
    batch::{mutate_all, mutate_paths, stage_all_to_commit},
    commit::commit_staged,
    mutation::mutate_file,
};
use sage_test_support::temp_dir::TestTempDir;

use crate::support::{Repository, git, init, open, refusal, resource};

#[test]
fn project_status_shares_one_change_budget_across_roots() {
    let [first, second] = [Repository::unborn(), Repository::unborn()];
    for repository in [&first, &second] {
        for i in 0..200 {
            repository.write(&format!("u{i:03}.txt"), "x\n");
        }
    }
    let roots = [("root-a", &first), ("root-b", &second)]
        .map(|(id, repository)| (id.to_owned(), Ok(open(repository.root()))));
    let status = first.run(sage_git::project_status(roots.into()));
    let listed = status
        .roots
        .iter()
        .map(|root| (root.changes.len(), root.truncated, root.changes_overflowed));
    assert_eq!(
        listed.collect::<Vec<_>>(),
        [(200, false, false), (MAX_STATUS_CHANGES - 200, true, true)]
    );
    assert!(status.truncated);
}

#[test]
fn a_file_removed_from_git_but_kept_on_disk_has_both_counts() {
    let repository = Repository::with(&[("kept.txt", b"one\ntwo\n")]);
    repository.git(&["rm", "-q", "--cached", "kept.txt"]);
    let status = repository.run(sage_git::status(&repository.workspace));
    let changes = status.unwrap().changes;
    let counts = changes.iter().map(|c| (c.additions, c.deletions));
    assert_eq!(
        counts.collect::<Vec<_>>(),
        [(Some(0), Some(2)), (Some(2), Some(0))]
    );
}

#[test]
fn more_changes_than_the_list_shows_are_all_staged_unstaged_and_committed() {
    let repository = Repository::unborn();
    let ws = &repository.workspace;
    let write_all = |text: &str| {
        for index in 0..=MAX_STATUS_CHANGES {
            repository.write(&format!("f{index:03}.txt"), text);
        }
    };
    write_all("one\n");
    repository.write("z.txt", "base\n");
    repository.write(".gitignore", "ignored.txt\n");
    repository.commit("seed");
    repository.git(&["checkout", "-q", "-b", "other"]);
    repository.write("z.txt", "theirs\n");
    repository.commit("theirs");
    repository.git(&["checkout", "-q", "-"]);
    write_all("two\n");
    repository.write("ignored.txt", "new\n");
    repository.write("new.txt", "new\n");
    let nested = repository.path("nested");
    fs::create_dir(&nested).unwrap();
    init(&nested);
    fs::write(nested.join("own.txt"), "own\n").unwrap();

    let staged = || {
        let names = repository.git(&["diff", "--cached", "--name-only"]);
        names.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let is_own = |name: &String| name != "ignored.txt" && !name.starts_with("nested");
    let everything = MAX_STATUS_CHANGES + 2;
    repository.run(mutate_all(ws, Stage)).unwrap();
    assert_eq!(staged().len(), everything);
    assert!(staged().iter().all(is_own));
    repository.run(mutate_all(ws, Unstage)).unwrap();
    assert_eq!(staged().len(), 0);
    assert!(repository.run(mutate_all(ws, Discard)).is_err());

    repository.git(&["add", "new.txt"]);
    assert!(repository.run(stage_all_to_commit(ws)).is_err());
    assert_eq!(staged(), ["new.txt"]);
    repository.git(&["reset", "-q"]);
    repository.run(stage_all_to_commit(ws)).unwrap();
    repository.run(commit_staged(ws, "Everything")).unwrap();
    let committed = repository.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(committed.lines().count(), everything);

    repository.write("z.txt", "ours\n");
    repository.git(&["commit", "-qam", "ours"]);
    let mut merge = std::process::Command::new("git");
    let merge = merge.current_dir(repository.root());
    let merge = merge.args(["merge", "-q", "other"]).output();
    assert!(!merge.unwrap().status.success());
    write_all("three\n");
    let same_folder_twice = ["r", "again"].map(|id| (id.to_owned(), Ok(open(repository.root()))));
    let status = repository.run(sage_git::project_status(same_folder_twice.into()));
    let listed: Vec<_> = status.roots.iter().map(|root| root.changes.len()).collect();
    assert_eq!(listed, [MAX_STATUS_CHANGES - 1, 1]);
    for root in &status.roots {
        let mut listed = root.changes.iter();
        assert!(listed.any(|change| change.resource.relative_path == "z.txt"));
    }
    let past_the_list = [resource("f000.txt"), resource("f300.txt")];
    assert!(
        repository
            .run(mutate_paths(ws, &past_the_list, Stage))
            .is_err()
    );
    let two = [resource("f000.txt"), resource("f001.txt")];
    repository.run(mutate_paths(ws, &two, Discard)).unwrap();
    repository.run(mutate_all(ws, Stage)).unwrap();
    let conflicts = repository.git(&["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(conflicts, "z.txt\n");
    let refused = repository.run(commit_staged(ws, "Merge")).unwrap_err();
    assert!(commit(&refused).contains("still have conflicts"));
    repository.write("z.txt", "both\n");
    repository.git(&["add", "z.txt"]);
    repository.run(commit_staged(ws, "Merge")).unwrap();
    let parents = repository.git(&["show", "-s", "--format=%P", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 2);
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_other_changes_and_their_counts() {
    let names = ["held.txt", "free.txt"];
    let repository = Repository::with(&names.map(|name| (name, &b"one\n"[..])));
    for name in names {
        repository.write(name, "one\ntwo\n");
    }
    let held = repository.path("held.txt");
    #[cfg(windows)]
    let _holder = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut alone = fs::OpenOptions::new();
        alone.read(true).share_mode(0).open(&held).unwrap()
    };
    #[cfg(unix)]
    {
        fs::remove_file(&held).unwrap();
        let mut fifo = std::process::Command::new("mkfifo");
        assert!(fifo.arg(&held).status().unwrap().success());
    }

    let status = repository.run(sage_git::status(&repository.workspace));
    let changes = status.unwrap().changes;
    let listed = changes
        .iter()
        .map(|change| (&*change.resource.relative_path, change.additions));
    assert_eq!(
        listed.collect::<Vec<_>>(),
        [("free.txt", Some(1)), ("held.txt", None)]
    );
}

#[test]
fn stage_unstage_discard_and_commit_round_trip() {
    let repository = Repository::with(&[("a.txt", b"one\n")]);
    let ws = &repository.workspace;
    let mutate = |path: &str, action: GitFileMutationAction| {
        repository.run(mutate_file(ws, &resource(path), action))
    };
    let statuses = || {
        let changes = repository.run(sage_git::status(ws)).unwrap().changes;
        let states = changes
            .iter()
            .map(|change| format!("{} {}", change.index_status, change.worktree_status));
        states.collect::<Vec<_>>()
    };

    repository.write("a.txt", "two\n");
    for (action, expected) in [
        (Stage, vec!["modified unchanged"]),
        (Unstage, vec!["unchanged modified"]),
        (Discard, vec![]),
    ] {
        mutate("a.txt", action).unwrap();
        assert_eq!(statuses(), expected, "after {action:?}");
    }
    assert_eq!(repository.read("a.txt"), "one\n");
    repository.write("a.txt", "three\n");
    mutate("a.txt", Stage).unwrap();
    repository.run(commit_staged(ws, "Update a")).unwrap();
    assert!(statuses().is_empty(), "the commit holds the staged edit");
    refusal(mutate("../outside.txt", Stage));
}

#[test]
fn files_that_are_no_longer_changed_do_not_stop_the_others() {
    let repository = Repository::with(&[("a.txt", b"one\n"), ("put back.txt", b"one\n")]);
    let ws = &repository.workspace;
    repository.write("a.txt", "two\n");
    let shown = ["a.txt", "put back.txt"].map(resource);
    let put_back = &shown[1];
    let change = |files: &[ResourceRef], action| {
        repository.run(mutate_paths(ws, files, action)).unwrap();
        repository.status()
    };
    assert_eq!(change(&shown, Stage), "M  a.txt\n");
    for action in [Stage, Unstage, Discard] {
        assert_eq!(change(&shown[1..], action), "M  a.txt\n", "{action:?}");
        repository.run(mutate_file(ws, put_back, action)).unwrap();
    }
    assert_eq!(change(&shown, Unstage), " M a.txt\n");
    assert_eq!(change(&shown, Discard), "");

    repository.git(&["rm", "-q", "--cached", "put back.txt"]);
    repository.run(mutate_file(ws, put_back, Stage)).unwrap();
    assert_eq!(
        repository.status(),
        "",
        "removed from Git, still in the folder"
    );
}

#[test]
fn the_last_commit_is_amended_or_undone_only_until_it_is_pushed() {
    let remote = TestTempDir::new("sage-git-last-commit-remote");
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let repository = Repository::with(&[("a.txt", b"x\n")]);
    let ws = &repository.workspace;
    let git = |args: &[&str]| repository.git(args).trim().to_owned();
    let write = |name: &str| {
        repository.write(name, "x\n");
        git(&["add", name]);
    };
    git(&["remote", "add", "origin", &remote.to_string_lossy()]);
    let head = || git(&["rev-parse", "HEAD"]);
    let amend = |sha: &str, message| repository.run(amend_last_commit(ws, sha, message));
    let undo = |sha: &str| repository.run(undo_last_commit(ws, sha));
    let sync = || repository.run(sync_listed_remote(ws, "origin"));
    sync().unwrap();
    let pushed = head();
    assert!(amend(&pushed, Some("other")).is_err() && undo(&pushed).is_err());

    write("b.txt");
    let author = "--author=Mira <mira@example.invalid>";
    git(&["commit", "-q", "-m", "add b", author]);
    write("c.txt");
    let shown = head();
    amend(&shown, None).unwrap();
    assert_eq!(git(&["log", "-1", "--format=%s %an"]), "add b Mira");
    assert!(amend(&shown, None).is_err() && undo(&shown).is_err());
    amend(&head(), Some("add both\n\n# kept")).unwrap();
    assert_eq!(undo(&head()).unwrap(), "add both\n\n# kept");
    assert_eq!(head(), pushed);
    assert_eq!(git(&["diff", "--cached", "--name-only"]), "b.txt\nc.txt");

    git(&["commit", "-q", "-m", "add both"]);
    let ahead = head();
    sync().unwrap();
    assert_eq!(git(&["rev-parse", "origin/main"]), ahead);
    git(&["reset", "-q", "--hard", &pushed]);
    sync().unwrap();
    assert_eq!(head(), ahead);
    git(&["reset", "-q", "--hard", &pushed]);
    write("d.txt");
    git(&["commit", "-q", "-m", "other"]);
    git(&["update-ref", "refs/remotes/origin/main", &pushed]);
    let push = push_listed_remote(ws, "origin");
    let error = remote_transport(&repository.run(push).unwrap_err());
    assert!(error.contains("commits that you don't have"), "{error}");
    let pulled = pull(&repository.run(pull_fast_forward(ws)).unwrap_err());
    for error in [pulled, sync().unwrap_err().to_string()] {
        assert!(error.contains("both have new commits"), "{error}");
    }
    git(&["remote", "set-url", "origin", "/no/such/place"]);
    let unreachable = pull(&repository.run(pull_fast_forward(ws)).unwrap_err());
    let expected = "Git could not fetch from the remote. Git says: ";
    assert!(unreachable.starts_with(expected), "{unreachable}");
}
