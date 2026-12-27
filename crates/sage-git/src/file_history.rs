use std::collections::HashMap;

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;
use serde::{Deserialize, Serialize};

use crate::{diff::path_before_rename, ensure_success, history::admit_subject, workspace::run_git};

const MAX_FILE_COMMITS: usize = 200;
const MAX_FILE_HISTORY_BYTES: usize = 512 * 1024;
const MAX_COMMITTED_BYTES: usize = 4 * 1024 * 1024;
const MAX_LOG_PATH_ARG_BYTES: usize = 16 * 1024;
const FIELDS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCommit {
    pub oid: String,
    pub author: String,
    pub authored_at: i64,
    pub subject: String,
}

pub async fn files_committed_since(
    workspace: &Workspace,
    seconds: i64,
    history: &[&str],
) -> AppResult<HashMap<String, i64>> {
    let since = format!("--since=@{seconds}");
    let max_count = format!("--max-count={MAX_FILE_COMMITS}");
    let base_args = [
        "log",
        "--first-parent",
        "-m",
        &max_count,
        "--name-only",
        "--relative",
        "-z",
        "--format=%x01%ct",
        &since,
    ];
    let mut committed = HashMap::new();
    let split = history.iter().position(|arg| *arg == "--");
    let path_tail = split.map(|idx| &history[idx + 1..]).unwrap_or(&[]);
    let total_bytes: usize = path_tail.iter().map(|p| p.len() + 1).sum();
    if total_bytes <= MAX_LOG_PATH_ARG_BYTES {
        let mut args = base_args.to_vec();
        args.extend(history);
        collect_committed_since(workspace, &args, &mut committed).await?;
        return Ok(committed);
    }
    let prefix = &history[..split.unwrap_or(0)];
    let mut start = 0;
    while start < path_tail.len() {
        let (mut bytes, mut end) = (0usize, start);
        while end < path_tail.len()
            && (end == start || bytes + path_tail[end].len() < MAX_LOG_PATH_ARG_BYTES)
        {
            bytes += path_tail[end].len() + 1;
            end += 1;
        }
        let mut args = base_args.to_vec();
        args.extend_from_slice(prefix);
        args.push("--");
        args.extend_from_slice(&path_tail[start..end]);
        collect_committed_since(workspace, &args, &mut committed).await?;
        start = end;
    }
    Ok(committed)
}

async fn collect_committed_since(
    workspace: &Workspace,
    args: &[&str],
    committed: &mut HashMap<String, i64>,
) -> AppResult<()> {
    let output = run_git(workspace, args, MAX_COMMITTED_BYTES).await?;
    if !output.succeeded() && !output.stdout_truncated {
        return Ok(());
    }
    let mut time = 0;
    for field in String::from_utf8_lossy(&output.stdout).split('\0') {
        if let Some(seconds) = field.strip_prefix('\u{1}') {
            time = seconds.parse().unwrap_or(0);
        } else {
            let path = field.strip_prefix('\n').unwrap_or(field);
            committed
                .entry(path.to_owned())
                .and_modify(|prev| *prev = (*prev).max(time))
                .or_insert(time);
        }
    }
    Ok(())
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
