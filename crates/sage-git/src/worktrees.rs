use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{ensure_success, workspace::run_git};

const MAX_WORKTREE_LIST_BYTES: usize = 1024 * 1024;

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
