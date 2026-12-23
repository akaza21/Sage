//! The commit graph pages without gaps, and worktrees list who uses which branch.

use std::{fs, process::Command};

use sage_domain::resource::ResourceRef;
use sage_git::{
    commit_graph::{commit_files, commit_graph},
    diff::{GitDiffScope, whole_file_diff},
    worktrees::list_worktrees,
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
    let agent = base.path().join("agent größe 日本");
    let path = agent.to_str().unwrap();
    let gone = base.path().join("gone");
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
    let option = runtime.block_on(commit_files(&workspace, "--output=x"));
    assert!(option.is_err());
}
