use sage_core::error::{AppError, AppResult};

use sage_domain::repository::GitRecentCommit;
use sage_workspace::Workspace;

pub(crate) const MAX_RECENT_COMMITS: usize = 64;
const MAX_COMMIT_SUBJECT_BYTES: usize = 255;
const MAX_COMMIT_LIST_BYTES: usize = 32 * 1024;
const GIT_SHA_BYTES: usize = 40;
const LOG_COUNT: &str = "65";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecentCommitList {
    pub(crate) commits: Vec<GitRecentCommit>,
    pub(crate) truncated: bool,
}

pub(crate) fn parse_recent_commits(
    bytes: &[u8],
    output_truncated: bool,
) -> AppResult<RecentCommitList> {
    let records = commit_records(bytes, output_truncated)?;
    let mut commits = Vec::new();
    let mut truncated = output_truncated;
    let mut fields = records.into_iter();
    while let Some(sha) = fields.next() {
        let Some(subject) = fields.next() else {
            if output_truncated {
                truncated = true;
                break;
            }
            return Err(AppError::Git("Git commit list record is incomplete".into()));
        };
        if commits.len() == MAX_RECENT_COMMITS {
            truncated = true;
            break;
        }
        commits.push(GitRecentCommit {
            sha: admit_sha(sha)?,
            subject: admit_subject(subject),
        });
    }
    Ok(RecentCommitList { commits, truncated })
}

pub(crate) async fn list_recent_commits(workspace: &Workspace) -> AppResult<RecentCommitList> {
    let head = crate::workspace::run_git(
        workspace,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        256,
    )
    .await?;
    if !head.succeeded() {
        return Ok(RecentCommitList {
            commits: Vec::new(),
            truncated: false,
        });
    }
    let output = crate::workspace::run_git(
        workspace,
        &[
            "log",
            "-n",
            LOG_COUNT,
            "--format=%H%x00%s%x00",
            "--no-decorate",
            "--",
        ],
        MAX_COMMIT_LIST_BYTES,
    )
    .await?;
    crate::ensure_success(&output)?;
    parse_recent_commits(&output.stdout, output.stdout_truncated)
}

fn admit_sha(value: &[u8]) -> AppResult<String> {
    let value = std::str::from_utf8(value)
        .map_err(|_| AppError::Git("Git returned an invalid commit identity".into()))?;
    let sha = value.trim().to_ascii_lowercase();
    if sha.len() == GIT_SHA_BYTES
        && sha
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Ok(sha);
    }
    Err(AppError::Git(
        "Git returned an invalid commit identity".into(),
    ))
}

pub(crate) fn admit_subject(value: &[u8]) -> String {
    let decoded = String::from_utf8_lossy(value);
    let mut subject = String::new();
    for ch in decoded.chars() {
        let ch = if ch.is_control() && ch != '\t' {
            '\u{fffd}'
        } else {
            ch
        };
        if subject.len() + ch.len_utf8() > MAX_COMMIT_SUBJECT_BYTES {
            break;
        }
        subject.push(ch);
    }
    subject
}

fn commit_records(bytes: &[u8], output_truncated: bool) -> AppResult<Vec<&[u8]>> {
    let bytes = trim_trailing_newlines(bytes);
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let complete = complete_nul_records(bytes, output_truncated)?;
    let mut records = complete.split(|byte| *byte == 0).collect::<Vec<_>>();
    if records.last().is_some_and(|record| record.is_empty()) {
        records.pop();
    }
    Ok(records)
}

fn trim_trailing_newlines(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

fn complete_nul_records(bytes: &[u8], output_truncated: bool) -> AppResult<&[u8]> {
    if bytes.is_empty() {
        return Ok(bytes);
    }
    if !output_truncated && !bytes.ends_with(&[0]) {
        return Err(AppError::Git("Git commit list record is incomplete".into()));
    }
    if !output_truncated {
        return Ok(bytes);
    }
    Ok(bytes
        .iter()
        .rposition(|byte| *byte == 0)
        .map_or(&[][..], |last| &bytes[..=last]))
}
