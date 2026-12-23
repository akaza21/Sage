use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::branches::valid_branch_name;
use crate::status::status_without_index_refresh;
use crate::workspace::{run_git, run_git_with_policy};
use crate::{GitProcessPolicy, budget, ensure_success};

const MAX_WORKTREE_LIST_BYTES: usize = 1024 * 1024;
const MAX_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_FILE_LIST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub is_main: bool,
    pub is_open_here: bool,
    /// Missing before the first commit.
    pub head: Option<String>,
    /// Missing when no branch is checked out.
    pub branch: Option<String>,
    pub locked: bool,
    /// The folder is gone, and only Git's record of it is left.
    pub missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeList {
    pub worktrees: Vec<Worktree>,
    pub truncated: bool,
}

pub async fn list_worktrees(workspace: &Workspace) -> AppResult<WorktreeList> {
    let output = run_git(
        workspace,
        &["worktree", "list", "--porcelain", "-z"],
        MAX_WORKTREE_LIST_BYTES,
    )
    .await?;
    ensure_success(&output)?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut records = text.split("\0\0").collect::<Vec<_>>();
    records.pop();
    let worktrees = records
        .into_iter()
        .enumerate()
        .map(|(index, record)| parse_worktree(workspace, index, record))
        .collect::<Option<_>>()
        .ok_or_else(|| AppError::Git("Git returned an unreadable worktree list".into()))?;
    Ok(WorktreeList {
        worktrees,
        truncated: output.stdout_truncated,
    })
}

fn parse_worktree(workspace: &Workspace, index: usize, record: &str) -> Option<Worktree> {
    let mut lines = record.split('\0');
    let path = PathBuf::from(lines.next()?.strip_prefix("worktree ")?);
    let mut worktree = Worktree {
        is_main: index == 0,
        is_open_here: path
            .canonicalize()
            .is_ok_and(|path| path == workspace.root()),
        path,
        ..Worktree::default()
    };
    for line in lines {
        match line.split_once(' ').unwrap_or((line, "")) {
            ("HEAD", oid) if oid.bytes().any(|byte| byte != b'0') => {
                worktree.head = Some(oid.into());
            }
            ("branch", name) => {
                worktree.branch = Some(name.strip_prefix("refs/heads/").unwrap_or(name).into());
            }
            ("locked", _) => worktree.locked = true,
            ("prunable", _) => worktree.missing = true,
            _ => {}
        }
    }
    Some(worktree)
}

pub async fn add_worktree(workspace: &Workspace, branch: &str, folder: &str) -> AppResult<()> {
    if !valid_branch_name(branch) {
        return refuse(format!("“{branch}” can't be the name of a branch."));
    }
    let path = sage_core::win32_path::simplified(Path::new(folder));
    let folder = path.to_string_lossy();
    if !path.is_absolute() {
        return refuse("Give the whole path of the new folder.");
    }
    if path.symlink_metadata().is_ok() {
        return refuse(format!("{folder} already exists."));
    }
    let head = run_git(
        workspace,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        1024,
    )
    .await?;
    if !head.status.success() {
        return refuse("Make a first commit, then create a worktree.");
    }
    let reference = format!("refs/heads/{branch}");
    let find = ["show-ref", "--verify", "--quiet", "--", &reference];
    if run_git(workspace, &find, 1).await?.status.success() {
        return refuse(format!("Branch “{branch}” already exists."));
    }
    let add = ["worktree", "add", "--quiet", "-b", branch, "--", &folder];
    let added = run_mutation(workspace, &add).await;
    if matches!(added, Err(AppError::Git(_))) {
        let commit = String::from_utf8_lossy(&head.stdout);
        let undo = ["update-ref", "-d", &reference, commit.trim()];
        let _ = run_mutation(workspace, &undo).await;
    }
    added
}

pub async fn remove_worktree(workspace: &Workspace, path: &Path) -> AppResult<()> {
    let listed = list_worktrees(workspace).await?.worktrees;
    let Some(worktree) = listed.iter().find(|worktree| worktree.path == path) else {
        return refuse("Git no longer lists this worktree.");
    };
    if worktree.is_main {
        return refuse("The main folder of a repository can't be deleted here.");
    }
    if worktree.is_open_here {
        return refuse("This worktree is open. Open another folder first.");
    }
    if worktree.locked {
        return refuse("This worktree is locked. Unlock it with Git first.");
    }
    let is_inside = |other: &Worktree| other.path != path && other.path.starts_with(path);
    if listed.iter().any(is_inside) {
        return refuse("Another worktree is inside this folder.");
    }
    if !worktree.missing {
        refuse_unsaved_work(path).await?;
    } else if path.symlink_metadata().is_ok() {
        return refuse("Git can't tell what is in this folder. Run “git worktree repair” first.");
    }
    if let (None, Some(head)) = (&worktree.branch, &worktree.head) {
        let find = [
            "for-each-ref",
            "--count=1",
            "--contains",
            head,
            "refs/heads",
            "refs/remotes",
        ];
        let branches = run_git(workspace, &find, 1024).await?;
        ensure_success(&branches)?;
        if branches.stdout.is_empty() {
            return refuse("It has commits that are on no branch. Create a branch for them first.");
        }
    }
    let path = path.to_string_lossy();
    let settings = ["-c", "status.showUntrackedFiles=all"];
    let remove = ["worktree", "remove", "--", &path];
    run_mutation(workspace, &[&settings[..], &remove[..]].concat()).await
}

async fn refuse_unsaved_work(path: &Path) -> AppResult<()> {
    let workspace = Workspace::open("", "", path)?;
    let status = status_without_index_refresh(&workspace).await?;
    if status.state != "repository" {
        return refuse("Git can't read this folder.");
    }
    if status.merge_in_progress
        || status.rebase_in_progress
        || status.cherry_pick_in_progress
        || status.revert_in_progress
    {
        return refuse("A merge, rebase, cherry-pick or revert is not finished in it.");
    }
    if !status.changes.is_empty() || status.changes_overflowed {
        return refuse("It has changes that are not committed.");
    }
    let files = run_git(&workspace, &["ls-files", "-v", "-z"], MAX_FILE_LIST_BYTES).await?;
    ensure_success(&files)?;
    if files.stdout_truncated {
        return refuse("It has too many files for Sage to check.");
    }
    let files = String::from_utf8_lossy(&files.stdout);
    let overlooked = files.split('\0').find_map(|file| {
        let (mark, name) = file.split_once(' ')?;
        let is_overlooked = mark == "S" || mark.starts_with(|c: char| c.is_ascii_lowercase());
        (is_overlooked && path.join(name).symlink_metadata().is_ok()).then_some(name)
    });
    if let Some(name) = overlooked {
        return refuse(format!(
            "Git was told to overlook changes in “{name}”, so Sage can't tell if it is saved. Undo that with “git update-index” first."
        ));
    }
    Ok(())
}

fn refuse<T>(why: impl Into<String>) -> AppResult<T> {
    Err(AppError::InvalidRequest(why.into()))
}

async fn run_mutation(workspace: &Workspace, arguments: &[&str]) -> AppResult<()> {
    let policy = GitProcessPolicy::mutation(budget::WHOLE_WORKTREE);
    let output =
        run_git_with_policy(workspace, arguments, MAX_MUTATION_OUTPUT_BYTES, policy).await?;
    ensure_success(&output)
}
