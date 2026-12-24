//! The commit graph pages without gaps, and worktrees list who uses which branch.

use std::{fs, process::Command};

use sage_core::win32_path::simplified;
use sage_domain::resource::ResourceRef;
use sage_git::{
    branch_diff::files_since_base,
    commit_graph::{commit_files, commit_graph},
    diff::{GitDiffScope, whole_file_diff},
    worktrees::{RemovedWorktree, add_worktree, list_worktrees, remove_worktree},
};
use sage_test_support::{
    factories::{fixture_git_stdout as git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

fn committed_repository(prefix: &str) -> TestTempDir {
    let dir = TestTempDir::new(prefix);
    init_fixture_git_repo(dir.path());
    fs::write(dir.path().join("readme.txt"), "first\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir
}

#[test]
fn pages_join_into_the_whole_history_while_new_commits_arrive() {
    let repository = committed_repository("sage-git-graph");
    let root = repository.path().to_path_buf();
    let commit = |message: &str| git(&root, &["commit", "-q", "--allow-empty", "-m", message]);
    git(&root, &["switch", "-q", "-c", "side,line"]);
    commit("größe 日本");
    git(&root, &["switch", "-q", "main"]);
    commit("on main");
    git(
        &root,
        &["merge", "-q", "--no-ff", "-m", "joined", "side,line"],
    );
    git(&root, &["tag", "-a", "v1", "-m", "release"]);
    let blob = git_stdout(&root, &["rev-parse", "HEAD:readme.txt"]);
    git(&root, &["tag", "a-file", blob.trim()]);
    fs::write(root.join("readme.txt"), "stashed\n").unwrap();
    git(&root, &["stash", "-q"]);
    let mut expected = git_stdout(&root, &["log", "--format=%H"])
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut page = runtime.block_on(commit_graph(&workspace, None, 1)).unwrap();
    let mut commits = page.commits;
    while let Some(next) = page.next {
        commit("made while scrolling");
        page = runtime
            .block_on(commit_graph(&workspace, Some(next), 1))
            .unwrap();
        commits.append(&mut page.commits);
    }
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
    let repository = committed_repository("sage-git-graph-order");
    let root = repository.path().to_path_buf();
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
    let path = root.join("import");
    fs::write(&path, import).unwrap();
    let status = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["fast-import", "--quiet"])
        .stdin(fs::File::open(path).unwrap())
        .status()
        .unwrap();
    assert!(status.success());

    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut commits = Vec::new();
    let mut next = None;
    loop {
        let page = runtime
            .block_on(commit_graph(&workspace, next.take(), 7))
            .unwrap();
        commits.extend(page.commits);
        next = page.next;
        if next.is_none() {
            break;
        }
    }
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
    let dir = TestTempDir::new("sage-git-graph-empty");
    git(dir.path(), &["init", "-q"]);
    let workspace = Workspace::open("project", "root", dir.path()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = runtime
        .block_on(commit_graph(&workspace, None, 50))
        .unwrap();
    assert!(page.commits.is_empty() && page.next.is_none());
    let list = runtime.block_on(list_worktrees(&workspace)).unwrap();
    assert_eq!(list.worktrees.len(), 1);
    assert_eq!(list.worktrees[0].head, None);
}

#[test]
fn a_commit_with_an_unusable_date_does_not_hide_the_graph() {
    let repository = committed_repository("sage-git-graph-dates");
    let root = repository.path().to_path_buf();
    let tree = git_stdout(&root, &["rev-parse", "HEAD^{tree}"]);
    let mut parent = git_stdout(&root, &["rev-parse", "HEAD"]);
    for date in ["", "99999999999999999999999 +0000"] {
        let commit = format!(
            "tree {}\nparent {}\nauthor Sage <sage@example.com> {date}\n\
             committer Sage <sage@example.com> 1700000000 +0000\n\nodd date\n",
            tree.trim(),
            parent.trim()
        );
        fs::write(root.join("commit"), commit).unwrap();
        let args = ["hash-object", "-w", "--literally", "-t", "commit", "commit"];
        parent = git_stdout(&root, &args);
        git(&root, &["update-ref", "refs/heads/main", parent.trim()]);
    }
    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = runtime
        .block_on(commit_graph(&workspace, None, 50))
        .unwrap();
    assert_eq!(page.commits.len(), 3);
    assert_eq!(page.commits[1].authored_at, 0);
    assert!(page.commits[2].authored_at > 0);
}

#[test]
fn worktrees_name_their_branch_and_state() {
    let base = TestTempDir::new("sage-git-worktrees");
    let repository = committed_repository("sage-git-worktrees-main");
    let root = repository.path().to_path_buf();
    let agent = simplified(&base.path().join("agent größe 日本"));
    let path = agent.to_str().unwrap();
    let gone = simplified(&base.path().join("gone"));
    let gone_path = gone.to_str().unwrap();
    git(&root, &["worktree", "add", "-q", "-b", "agent/work", path]);
    git(&root, &["worktree", "add", "-q", "--detach", gone_path]);
    git(&root, &["worktree", "lock", "--reason", "busy\nhere", path]);
    fs::remove_dir_all(&gone).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (opened, open_index) in [(&root, 0), (&agent, 1)] {
        let workspace = Workspace::open("project", "root", opened).unwrap();
        let list = runtime.block_on(list_worktrees(&workspace)).unwrap();
        assert!(!list.truncated);
        let seen = list.worktrees.iter().map(|worktree| {
            (
                worktree.branch.as_deref(),
                worktree.is_main,
                worktree.locked,
                worktree.missing,
            )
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
        assert!(
            list.worktrees
                .iter()
                .all(|worktree| worktree.head.is_some())
        );
        let open = list.worktrees.iter().position(|w| w.is_open_here);
        assert_eq!(open, Some(open_index));
    }
}

#[test]
fn a_worktree_is_added_and_removed_only_when_nothing_is_lost() {
    let base = TestTempDir::new("sage-git-worktree-changes");
    let repository = committed_repository("sage-git-worktree-changes-main");
    let root = repository.path().to_path_buf();
    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let resolved = base.path().join("größe 日本").join("work");
    let folder = simplified(&resolved);
    let add = |branch: &str| {
        let folder = resolved.to_str().unwrap();
        runtime.block_on(add_worktree(&workspace, branch, folder))
    };
    let listed = || {
        let list = runtime.block_on(list_worktrees(&workspace)).unwrap();
        list.worktrees
    };
    let remove = |index: usize| {
        let path = &listed()[index].path;
        let removed = runtime.block_on(remove_worktree(&workspace, path));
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
        runtime
            .block_on(add_worktree(&workspace, "new", "work"))
            .is_err()
    );
    let blocked = base.path().join("file");
    fs::write(&blocked, "").unwrap();
    let blocked = blocked.join("work");
    let blocked = blocked.to_str().unwrap();
    let failed = runtime.block_on(add_worktree(&workspace, "agent/work", blocked));
    assert!(failed.is_err());
    add("agent/work").unwrap();
    assert!(add("other").is_err());
    assert_eq!(git_stdout(&root, &["branch", "--list", "other"]), "");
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
    git(&root, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(folder.join("new.txt"), "mine\n").unwrap();
    refused(1, "not committed");
    git(&folder, &["add", "."]);
    git(&folder, &["switch", "-q", "--detach"]);
    git(&folder, &["commit", "-q", "-m", "on no branch"]);
    refused(1, "on no branch");
    git(&folder, &["switch", "-q", "-c", "kept"]);
    git(&root, &["worktree", "lock", folder.to_str().unwrap()]);
    refused(1, "locked");
    git(&root, &["worktree", "unlock", folder.to_str().unwrap()]);
    let inner = folder.join("inner");
    git(
        &root,
        &["worktree", "add", "-q", "--detach", inner.to_str().unwrap()],
    );
    refused(1, "inside");
    remove(2).unwrap();
    remove(1).unwrap();
    assert!(!folder.exists());
    assert!(!git_stdout(&root, &["branch", "--list", "kept"]).is_empty());

    add("gone").unwrap();
    let git_file = fs::read(folder.join(".git")).unwrap();
    fs::remove_file(folder.join(".git")).unwrap();
    refused(1, "repair");
    fs::write(folder.join(".git"), git_file).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    remove(1).unwrap();
    let remove_unlisted = || {
        runtime
            .block_on(remove_worktree(&workspace, &folder))
            .unwrap()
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

    let deep = root.join("x".repeat(120)).join("y".repeat(120));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file.txt"), "deep\n").unwrap();
    git(&root, &["config", "core.longpaths", "true"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "deep"]);
    git(&root, &["config", "--unset", "core.longpaths"]);
    add("deep").unwrap();
    remove(1).unwrap();
    assert_eq!(listed().len(), 1);
}

#[test]
fn a_commit_shows_its_own_changes_and_a_merge_what_it_brought() {
    let repository = committed_repository("sage-git-graph-files");
    let root = repository.path().to_path_buf();
    git(&root, &["switch", "-q", "-c", "side"]);
    fs::write(root.join("side.txt"), "side\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "side"]);
    git(&root, &["switch", "-q", "main"]);
    git(&root, &["mv", "readme.txt", "guide.txt"]);
    git(&root, &["commit", "-q", "-m", "renamed"]);
    git(&root, &["merge", "-q", "--no-ff", "-m", "joined", "side"]);
    fs::create_dir(root.join("readme.txt")).unwrap();

    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (commit, path, status, lines) in [
        ("HEAD", "side.txt", "added", 1),
        ("HEAD~1", "guide.txt", "renamed", 0),
        ("HEAD~2", "readme.txt", "added", 1),
    ] {
        let oid = git_stdout(&root, &["rev-parse", commit]).trim().to_owned();
        let (files, cut) = runtime.block_on(commit_files(&workspace, &oid)).unwrap();
        let listed = files.iter().map(|file| {
            let path = file.resource.relative_path.as_str();
            (path, file.worktree_status.as_str())
        });
        assert_eq!(listed.collect::<Vec<_>>(), [(path, status)], "{commit}");
        assert!(!cut);
        let resource = ResourceRef {
            root_id: "root".into(),
            relative_path: path.into(),
        };
        let scope = Some(GitDiffScope::Commit(oid));
        let diff = whole_file_diff(&workspace, &resource, scope);
        let hunks = runtime.block_on(diff).unwrap().hunks;
        assert_eq!(hunks.iter().map(|h| h.lines.len()).sum::<usize>(), lines);
    }
    let guide = ResourceRef {
        root_id: "root".into(),
        relative_path: "guide.txt".into(),
    };
    let scope = Some(GitDiffScope::File(root.join("side.txt")));
    let compared = runtime.block_on(whole_file_diff(&workspace, &guide, scope));
    let lines = compared.unwrap().hunks.remove(0).lines;
    let lines = lines.iter().map(|line| (&*line.kind, &*line.text));
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [("removed", "side"), ("added", "first")]
    );
    let scope = Some(GitDiffScope::File(root.join("gone.txt")));
    let missing = runtime.block_on(whole_file_diff(&workspace, &guide, scope));
    assert!(missing.is_err());
    let option = runtime.block_on(commit_files(&workspace, "--output=x"));
    assert!(option.is_err());
}

#[test]
fn a_branch_shows_what_it_changed_since_it_left_its_base() {
    let repository = committed_repository("sage-git-since-base");
    let root = repository.path().to_path_buf();
    git(&root, &["switch", "-q", "-c", "side"]);
    fs::write(root.join("side.txt"), "side\n").unwrap();
    git(&root, &["mv", "readme.txt", "guide.txt"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "side"]);
    git(&root, &["switch", "-q", "main"]);
    fs::write(root.join("later.txt"), "later\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "later"]);
    fs::write(root.join("open.txt"), "not committed\n").unwrap();

    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listed = files_since_base(&workspace, "refs/heads/main", "refs/heads/side");
    let (files, is_cut) = runtime.block_on(listed).unwrap();
    assert!(!is_cut);
    let shown = files.iter().map(|file| {
        let scope = Some(GitDiffScope::SinceBase {
            base: "refs/heads/main".into(),
            head: "refs/heads/side".into(),
        });
        let diff = whole_file_diff(&workspace, &file.resource, scope);
        let hunks = runtime.block_on(diff).unwrap().hunks;
        let path = file.resource.relative_path.as_str();
        (
            path,
            file.worktree_status.as_str(),
            file.additions,
            hunks.len(),
        )
    });
    let expected = [
        ("guide.txt", "renamed", Some(0), 0),
        ("side.txt", "added", Some(1), 1),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), expected);
    let option = files_since_base(&workspace, "--output=x", "refs/heads/side");
    assert!(runtime.block_on(option).is_err());
}
