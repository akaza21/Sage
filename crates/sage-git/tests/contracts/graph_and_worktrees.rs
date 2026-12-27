//! The commit graph pages without gaps, and worktrees list who uses which branch.

use std::{fs, process::Command};

use sage_core::win32_path::simplified;
use sage_git::{
    branch_diff::files_since_base,
    change_stamp::{change_stamp, ref_stamp},
    commit_graph::{GraphCommit, commit_files, commit_graph},
    diff::{GitDiffScope, whole_file_diff},
    worktrees::{RemovedWorktree, add_worktree, list_worktrees, remove_worktree},
};
use sage_test_support::temp_dir::TestTempDir;

use crate::support::{Repository, git, open, resource};

fn repository() -> Repository {
    Repository::with(&[("readme.txt", b"first\n")])
}

fn all_pages(repository: &Repository, size: usize, between: impl Fn()) -> Vec<GraphCommit> {
    let mut commits = Vec::new();
    let mut next = None;
    loop {
        let page = repository.run(commit_graph(&repository.workspace, next, size));
        let page = page.unwrap();
        commits.extend(page.commits);
        if page.next.is_none() {
            return commits;
        }
        next = page.next;
        between();
    }
}

#[test]
fn pages_join_into_the_whole_history_while_new_commits_arrive() {
    let repository = repository();
    let commit = |message: &str| {
        repository.git(&["commit", "-q", "--allow-empty", "-m", message]);
    };
    repository.git(&["switch", "-q", "-c", "side,line"]);
    commit("größe 日本");
    repository.git(&["switch", "-q", "main"]);
    commit("on main");
    repository.git(&["merge", "-q", "--no-ff", "-m", "joined", "side,line"]);
    repository.git(&["tag", "-a", "v1", "-m", "release"]);
    let blob = repository.git(&["rev-parse", "HEAD:readme.txt"]);
    repository.git(&["tag", "a-file", blob.trim()]);
    repository.write("readme.txt", "stashed\n");
    repository.git(&["stash", "-q"]);
    let mut expected = repository
        .git(&["log", "--format=%H"])
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    let commits = all_pages(&repository, 1, || commit("made while scrolling"));
    let mut listed = commits.iter().map(|c| c.oid.clone()).collect::<Vec<_>>();
    listed.sort();
    expected.sort();
    assert_eq!(listed, expected);

    let joined = &commits[0];
    assert!(joined.is_head);
    assert_eq!(joined.refs, ["refs/heads/main", "refs/tags/v1"]);
    assert_eq!(joined.parents.len(), 2);
    let side = commits.iter().find(|c| c.subject == "größe 日本").unwrap();
    assert_eq!(side.refs, ["refs/heads/side,line"]);
    assert_eq!(side.author, "Sage Fixture");
    assert!(side.authored_at > 0);
}

#[test]
fn a_parent_is_below_its_child_when_both_have_the_same_time() {
    let repository = repository();
    let mut import = String::new();
    for index in 1..=40 {
        import += &format!(
            "commit refs/heads/step-{index:02}\nmark :{index}\n\
             committer A <a@example.invalid> 1700000000 +0000\ndata 1\nx\n"
        );
        if index > 1 {
            import += &format!("from :{}\n", index - 1);
        }
        import += "\n";
    }
    let path = repository.path("import");
    fs::write(&path, import).unwrap();
    let imported = Command::new("git")
        .current_dir(repository.root())
        .args(["fast-import", "--quiet"])
        .stdin(fs::File::open(path).unwrap())
        .status();
    assert!(imported.unwrap().success());
    let commits = all_pages(&repository, 7, || {});
    assert_eq!(commits.len(), 41);
    for (place, commit) in commits.iter().enumerate() {
        for parent in &commit.parents {
            let below = commits.iter().position(|c| c.oid == *parent).unwrap();
            assert!(place < below, "{place} must be above {below}");
        }
    }
}

#[test]
fn an_empty_repository_has_an_empty_graph() {
    let repository = Repository::unborn();
    let page = repository.run(commit_graph(&repository.workspace, None, 50));
    let page = page.unwrap();
    assert!(page.commits.is_empty() && page.next.is_none());
    let list = repository.run(list_worktrees(&repository.workspace));
    let list = list.unwrap();
    assert_eq!(list.worktrees.len(), 1);
    assert_eq!(list.worktrees[0].head, None);
}

#[test]
fn a_commit_with_an_unusable_date_does_not_hide_the_graph() {
    let repository = repository();
    let tree = repository.git(&["rev-parse", "HEAD^{tree}"]);
    let mut parent = repository.git(&["rev-parse", "HEAD"]);
    for date in ["", "99999999999999999999999 +0000"] {
        let commit = format!(
            "tree {}\nparent {}\nauthor Sage <sage@example.com> {date}\n\
             committer Sage <sage@example.com> 1700000000 +0000\n\nodd date\n",
            tree.trim(),
            parent.trim()
        );
        repository.write("commit", commit);
        let args = ["hash-object", "-w", "--literally", "-t", "commit", "commit"];
        parent = repository.git(&args);
        repository.git(&["update-ref", "refs/heads/main", parent.trim()]);
    }
    let commits = all_pages(&repository, 50, || {});
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[1].authored_at, 0);
    assert!(commits[2].authored_at > 0);
}

#[test]
fn worktrees_name_their_branch_and_state() {
    let base = TestTempDir::new("sage-git-worktrees");
    let repository = repository();
    let agent = simplified(&base.path().join("agent größe 日本"));
    let path = agent.to_str().unwrap();
    let gone = simplified(&base.path().join("gone"));
    let gone_path = gone.to_str().unwrap();
    let stamp_before = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    repository.git(&["worktree", "add", "-q", "-b", "agent/work", path]);
    let stamp_after_add = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    assert_ne!(stamp_before.0, stamp_after_add.0);
    assert_ne!(stamp_before.1, stamp_after_add.1);
    repository.git(&["worktree", "add", "-q", "--detach", gone_path]);
    let stamp_after_detach = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    assert_ne!(stamp_after_add.0, stamp_after_detach.0);
    assert_ne!(stamp_after_add.1, stamp_after_detach.1);
    repository.git(&["worktree", "lock", "--reason", "busy\nhere", path]);
    let stamp_after_lock = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    assert_ne!(stamp_after_detach.0, stamp_after_lock.0);
    assert_ne!(stamp_after_detach.1, stamp_after_lock.1);

    // Staging in another worktree must not invalidate this checkout's stamps.
    fs::write(agent.join("readme.txt"), "staged in worktree\n").unwrap();
    git(&agent, &["add", "readme.txt"]);
    assert_eq!(
        (
            change_stamp(repository.root()),
            ref_stamp(repository.root()),
        ),
        stamp_after_lock
    );

    // Tag add and delete must invalidate both change_stamp and ref_stamp.
    repository.git(&["tag", "v2"]);
    let stamp_after_tag = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    assert_ne!(stamp_after_lock.0, stamp_after_tag.0);
    assert_ne!(stamp_after_lock.1, stamp_after_tag.1);
    repository.git(&["tag", "-d", "v2"]);
    let stamp_after_tag_del = (
        change_stamp(repository.root()),
        ref_stamp(repository.root()),
    );
    assert_ne!(stamp_after_tag.0, stamp_after_tag_del.0);
    assert_ne!(stamp_after_tag.1, stamp_after_tag_del.1);

    fs::remove_dir_all(&gone).unwrap();

    for (opened, open_index) in [(repository.root(), 0), (&agent, 1)] {
        let list = repository.run(list_worktrees(&open(opened))).unwrap();
        assert!(!list.truncated);
        let seen = list.worktrees.iter().map(|worktree| {
            let branch = worktree.branch.as_deref();
            (branch, worktree.is_main, worktree.locked, worktree.missing)
        });
        assert_eq!(
            seen.collect::<Vec<_>>(),
            [
                (Some("main"), true, false, false),
                (Some("agent/work"), false, true, false),
                (None, false, false, true),
            ]
        );
        assert!(list.worktrees[1].path.ends_with("agent größe 日本"));
        assert!(list.worktrees.iter().all(|w| w.head.is_some()));
        let open = list.worktrees.iter().position(|w| w.is_open_here);
        assert_eq!(open, Some(open_index));
    }
}

#[test]
fn a_worktree_is_added_and_removed_only_when_nothing_is_lost() {
    let base = TestTempDir::new("sage-git-worktree-changes");
    let repository = repository();
    let workspace = &repository.workspace;
    let resolved = base.path().join("größe 日本").join("work");
    let folder = simplified(&resolved);
    let add = |branch: &str| {
        let folder = resolved.to_str().unwrap();
        repository.run(add_worktree(workspace, branch, folder))
    };
    let listed = || {
        let list = repository.run(list_worktrees(workspace)).unwrap();
        list.worktrees
    };
    let remove = |index: usize| {
        let path = &listed()[index].path;
        let removed = repository.run(remove_worktree(workspace, path));
        removed.map_err(|error| error.public_message())
    };
    let refused = |index: usize, why: &str| {
        let message = remove(index).unwrap_err();
        assert!(message.contains(why), "{message}");
    };

    for bad in ["main", "-f", "a..b", ""] {
        assert!(add(bad).is_err(), "{bad}");
    }
    assert!(
        repository
            .run(add_worktree(workspace, "new", "work"))
            .is_err()
    );
    let blocked = base.path().join("file");
    fs::write(&blocked, "").unwrap();
    let blocked = blocked.join("work");
    let blocked = blocked.to_str().unwrap();
    let failed = repository.run(add_worktree(workspace, "agent/work", blocked));
    assert!(failed.is_err());
    add("agent/work").unwrap();
    assert!(add("other").is_err());
    assert_eq!(repository.git(&["branch", "--list", "other"]), "");
    assert_eq!(listed()[1].branch.as_deref(), Some("agent/work"));
    refused(0, "main folder");

    let tracked = folder.join("readme.txt");
    let committed = fs::read(&tracked).unwrap();
    for (hide, show) in [
        ("--skip-worktree", "--no-skip-worktree"),
        ("--assume-unchanged", "--no-assume-unchanged"),
    ] {
        git(&folder, &["update-index", hide, "readme.txt"]);
        fs::write(&tracked, "mine\n").unwrap();
        refused(1, "readme.txt");
        fs::write(&tracked, &committed).unwrap();
        git(&folder, &["update-index", show, "readme.txt"]);
    }
    repository.git(&["config", "status.showUntrackedFiles", "no"]);
    fs::write(folder.join("new.txt"), "mine\n").unwrap();
    refused(1, "not committed");
    git(&folder, &["add", "."]);
    git(&folder, &["switch", "-q", "--detach"]);
    git(&folder, &["commit", "-q", "-m", "on no branch"]);
    refused(1, "on no branch");
    git(&folder, &["switch", "-q", "-c", "kept"]);
    repository.git(&["worktree", "lock", folder.to_str().unwrap()]);
    refused(1, "locked");
    repository.git(&["worktree", "unlock", folder.to_str().unwrap()]);
    let inner = folder.join("inner");
    let inner = inner.to_str().unwrap();
    repository.git(&["worktree", "add", "-q", "--detach", inner]);
    refused(1, "inside");
    remove(2).unwrap();
    remove(1).unwrap();
    assert!(!folder.exists());
    assert!(!repository.git(&["branch", "--list", "kept"]).is_empty());

    add("gone").unwrap();
    let git_file = fs::read(folder.join(".git")).unwrap();
    fs::remove_file(folder.join(".git")).unwrap();
    refused(1, "repair");
    fs::write(folder.join(".git"), git_file).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    remove(1).unwrap();
    let remove_unlisted = || {
        let removed = repository.run(remove_worktree(workspace, &folder));
        removed.unwrap()
    };
    fs::create_dir_all(folder.join("empty")).unwrap();
    fs::write(folder.join("mine.txt"), "mine\n").unwrap();
    assert_eq!(remove_unlisted(), RemovedWorktree::FilesStay);
    assert!(folder.join("empty").exists());
    fs::remove_file(folder.join("mine.txt")).unwrap();
    assert_eq!(remove_unlisted(), RemovedWorktree::WithFolder);
    assert!(!folder.exists());

    #[cfg(windows)]
    {
        add("held").unwrap();
        let mut holder = std::process::Command::new("cmd")
            .current_dir(&folder)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        refused(1, "Another program is using");
        assert!(folder.join("readme.txt").exists());
        holder.kill().unwrap();
        holder.wait().unwrap();
        remove(1).unwrap();
    }

    let deep = repository.path(&"x".repeat(120)).join("y".repeat(120));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file.txt"), "deep\n").unwrap();
    repository.git(&["config", "core.longpaths", "true"]);
    repository.git(&["add", "."]);
    repository.git(&["commit", "-q", "-m", "deep"]);
    repository.git(&["config", "--unset", "core.longpaths"]);
    add("deep").unwrap();
    remove(1).unwrap();
    assert_eq!(listed().len(), 1);
}

#[test]
fn a_commit_shows_its_own_changes_and_a_merge_what_it_brought() {
    let repository = repository();
    repository.git(&["switch", "-q", "-c", "side"]);
    repository.write("side.txt", "side\n");
    repository.commit("side");
    repository.git(&["switch", "-q", "main"]);
    repository.git(&["mv", "readme.txt", "guide.txt"]);
    repository.commit("renamed");
    repository.git(&["merge", "-q", "--no-ff", "-m", "joined", "side"]);
    fs::create_dir(repository.path("readme.txt")).unwrap();

    let workspace = &repository.workspace;
    let hunks = |path: &str, scope| {
        let diff = repository.run(whole_file_diff(workspace, &resource(path), scope));
        diff.map(|diff| diff.hunks)
    };
    for (commit, path, status, lines) in [
        ("HEAD", "side.txt", "added", 1),
        ("HEAD~1", "guide.txt", "renamed", 0),
        ("HEAD~2", "readme.txt", "added", 1),
    ] {
        let oid = repository.git(&["rev-parse", commit]).trim().to_owned();
        let (files, cut) = repository.run(commit_files(workspace, &oid)).unwrap();
        let listed = files.iter().map(|file| {
            let path = file.resource.relative_path.as_str();
            (path, file.worktree_status.as_str())
        });
        assert_eq!(listed.collect::<Vec<_>>(), [(path, status)], "{commit}");
        assert!(!cut);
        let scope = Some(GitDiffScope::Commit(oid));
        let hunks = hunks(path, scope).unwrap();
        assert_eq!(hunks.iter().map(|h| h.lines.len()).sum::<usize>(), lines);
    }
    let compared = |file: &str| {
        let scope = GitDiffScope::File(repository.path(file));
        hunks("guide.txt", Some(scope))
    };
    let lines = compared("side.txt").unwrap().remove(0).lines;
    let lines = lines.iter().map(|line| (&*line.kind, &*line.text));
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [("removed", "side"), ("added", "first")]
    );
    assert!(compared("gone.txt").is_err());
    let option = repository.run(commit_files(workspace, "--output=x"));
    assert!(option.is_err());
}

#[test]
fn a_branch_shows_what_it_changed_since_it_left_its_base() {
    let repository = repository();
    repository.git(&["switch", "-q", "-c", "side"]);
    repository.write("side.txt", "side\n");
    repository.git(&["mv", "readme.txt", "guide.txt"]);
    repository.commit("side");
    repository.git(&["switch", "-q", "main"]);
    repository.write("later.txt", "later\n");
    repository.commit("later");
    repository.write("open.txt", "not committed\n");

    let workspace = &repository.workspace;
    let listed = files_since_base(workspace, "refs/heads/main", "refs/heads/side");
    let (files, is_cut) = repository.run(listed).unwrap();
    assert!(!is_cut);
    let shown = files.iter().map(|file| {
        let scope = Some(GitDiffScope::SinceBase {
            base: "refs/heads/main".into(),
            head: "refs/heads/side".into(),
        });
        let diff = whole_file_diff(workspace, &file.resource, scope);
        let hunks = repository.run(diff).unwrap().hunks.len();
        let path = file.resource.relative_path.as_str();
        (path, &*file.worktree_status, file.additions, hunks)
    });
    let expected = [
        ("guide.txt", "renamed", Some(0), 0),
        ("side.txt", "added", Some(1), 1),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), expected);
    let option = files_since_base(workspace, "--output=x", "refs/heads/side");
    assert!(repository.run(option).is_err());
}
