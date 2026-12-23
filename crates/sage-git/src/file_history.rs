use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{ensure_success, history::admit_subject, workspace::run_git};

const MAX_FILE_COMMITS: usize = 200;
const MAX_FILE_HISTORY_BYTES: usize = 512 * 1024;
const MAX_TIME_BYTES: usize = 64;
const FIELDS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub oid: String,
    pub author: String,
    pub authored_at: i64,
    pub subject: String,
}

pub async fn last_committed_at(
    workspace: &Workspace,
    relative_path: Option<&str>,
) -> AppResult<Option<i64>> {
    let mut args = vec!["log", "--max-count=1", "--format=%ct", "--"];
    args.extend(relative_path);
    let output = run_git(workspace, &args, MAX_TIME_BYTES).await?;
    if !output.succeeded() {
        return Ok(None);
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().parse().ok())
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
