use std::collections::HashMap;

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{diff::path_before_rename, ensure_success, history::admit_subject, workspace::run_git};

const MAX_FILE_COMMITS: usize = 200;
const MAX_FILE_HISTORY_BYTES: usize = 512 * 1024;
const MAX_COMMITTED_BYTES: usize = 4 * 1024 * 1024;
const FIELDS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub oid: String,
    pub author: String,
    pub authored_at: i64,
    pub subject: String,
}

pub async fn files_committed_since(
    workspace: &Workspace,
    seconds: i64,
    branches: &[&str],
) -> AppResult<HashMap<String, i64>> {
    let since = format!("--since=@{seconds}");
    let mut args = vec![
        "log",
        "--first-parent",
        "-m",
        "--name-only",
        "--relative",
        "-z",
        "--format=%x01%ct",
        &since,
    ];
    args.extend(branches);
    let output = run_git(workspace, &args, MAX_COMMITTED_BYTES).await?;
    let mut committed = HashMap::new();
    if !output.succeeded() && !output.stdout_truncated {
        return Ok(committed);
    }
    let mut time = 0;
    for field in String::from_utf8_lossy(&output.stdout).split('\0') {
        if let Some(seconds) = field.strip_prefix('\u{1}') {
            time = seconds.parse().unwrap_or(0);
        } else {
            let path = field.strip_prefix('\n').unwrap_or(field);
            committed.entry(path.to_owned()).or_insert(time);
        }
    }
    Ok(committed)
}

pub async fn file_history(
    workspace: &Workspace,
    relative_path: &str,
    count: usize,
) -> AppResult<Vec<FileCommit>> {
    let head = run_git(
        workspace,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        crate::oid::MAX_GIT_OID_BYTES,
    )
    .await?;
    if !head.succeeded() {
        return Ok(Vec::new());
    }
    let commits = commits_of(workspace, relative_path, count).await?;
    if commits.is_empty()
        && let Some(old_path) = path_before_rename(workspace, "HEAD", relative_path).await?
    {
        return commits_of(workspace, &old_path, count).await;
    }
    Ok(commits)
}

async fn commits_of(
    workspace: &Workspace,
    relative_path: &str,
    count: usize,
) -> AppResult<Vec<FileCommit>> {
    let output = run_git(
        workspace,
        &[
            "log",
            "-z",
            "--follow",
            &format!("--max-count={}", count.min(MAX_FILE_COMMITS)),
            "--no-show-signature",
            "--no-patch",
            "--encoding=UTF-8",
            "--format=%H%x00%an%x00%at%x00%s",
            "--",
            relative_path,
        ],
        MAX_FILE_HISTORY_BYTES,
    )
    .await?;
    ensure_success(&output)?;
    let fields: Vec<_> = output.stdout.split(|byte| *byte == 0).collect();
    let mut records: Vec<_> = fields.chunks_exact(FIELDS).collect();
    if output.stdout_truncated {
        records.pop();
    }
    records
        .into_iter()
        .map(|record| {
            let text = |index: usize| std::str::from_utf8(record[index]).ok();
            Some(FileCommit {
                oid: text(0)?.to_owned(),
                author: admit_subject(record[1]),
                authored_at: text(2)?.parse().ok()?,
                subject: admit_subject(record[3]),
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| AppError::Git("Git returned an unreadable commit list".into()))
}
