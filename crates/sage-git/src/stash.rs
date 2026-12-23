//! Stashes are named by their commit, never by position, because another
//! program can add or drop one at any time.

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{
    GitOutput, GitProcessPolicy, budget, ensure_success,
    history::admit_subject,
    in_progress::{InProgress, in_progress},
    workspace::{run_git, run_git_with_policy},
};

const MAX_STASHES: usize = 200;
const LIST_COUNT: &str = "-n201";
const MAX_STASH_LIST_BYTES: usize = 1024 * 1024;
const MAX_UNTRACKED_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    pub oid: String,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashList {
    pub stashes: Vec<Stash>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashApplied {
    Complete,
    /// The files came back, but not which of the changes were staged.
    NotStaged,
    Conflicts,
}

pub async fn list_stashes(workspace: &Workspace) -> AppResult<StashList> {
    let output = run_git(
        workspace,
        &[
            "stash",
            "list",
            LIST_COUNT,
            "-z",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--format=%H%x00%ct%x00%gs",
        ],
        MAX_STASH_LIST_BYTES,
    )
    .await?;
    ensure_success(&output)?;
    let fields = output.stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut records = fields.chunks_exact(3).collect::<Vec<_>>();
    if output.stdout_truncated {
        records.pop();
    }
    let truncated = output.stdout_truncated || records.len() > MAX_STASHES;
    let stashes = records
        .into_iter()
        .take(MAX_STASHES)
        .map(|record| {
            let number = std::str::from_utf8(record[1]).ok()?.parse().ok()?;
            Some(Stash {
                oid: String::from_utf8(record[0].to_vec()).ok()?,
                message: admit_subject(record[2]),
                created_at: number,
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| AppError::Git("Git returned an unreadable stash list".into()))?;
    Ok(StashList { stashes, truncated })
}

pub async fn save_stash(
    workspace: &Workspace,
    message: Option<&str>,
    include_untracked: bool,
) -> AppResult<()> {
    let message = message.map(crate::commit::normalize_message).transpose()?;
    refuse_unfinished_work(workspace).await?;
    let before = newest_stash(workspace).await?;
    let mut args = vec!["stash", "push", "--quiet"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if let Some(message) = &message {
        args.extend(["-m", message]);
    }
    let saved = change(workspace, &args).await?;
    if newest_stash(workspace).await? != before {
        return ensure_success(&saved).map_err(|error| {
            AppError::GitEffectUnknown(format!("the stash was saved, but {error}"))
        });
    }
    ensure_success(&saved)?;
    Err(AppError::InvalidRequest("There is nothing to stash".into()))
}

/// Brings the changes back and keeps the stash.
pub async fn apply_stash(workspace: &Workspace, oid: &str) -> AppResult<StashApplied> {
    position(workspace, oid).await?;
    refuse_unfinished_work(workspace).await?;
    refuse_untracked_in_the_way(workspace, oid).await?;
    let staged = change(workspace, &["stash", "apply", "--quiet", "--index", oid]).await?;
    if staged.succeeded() {
        return Ok(StashApplied::Complete);
    }
    if !String::from_utf8_lossy(&staged.stderr).contains("without --index") {
        return unfinished(workspace, &staged).await;
    }
    let unstaged = change(workspace, &["stash", "apply", "--quiet", oid]).await?;
    if unstaged.succeeded() {
        return Ok(StashApplied::NotStaged);
    }
    unfinished(workspace, &unstaged).await
}

/// Drops the stash only after everything in it came back.
pub async fn pop_stash(workspace: &Workspace, oid: &str) -> AppResult<StashApplied> {
    let applied = apply_stash(workspace, oid).await?;
    if applied == StashApplied::Complete {
        drop_stash(workspace, oid).await?;
    }
    Ok(applied)
}

pub async fn drop_stash(workspace: &Workspace, oid: &str) -> AppResult<()> {
    let name = format!("stash@{{{}}}", position(workspace, oid).await?);
    let dropped = change(workspace, &["stash", "drop", &name]).await?;
    ensure_success(&dropped)?;
    let report = String::from_utf8_lossy(&dropped.stdout);
    let gone = report
        .trim_end()
        .rsplit_once('(')
        .and_then(|(_, oid)| oid.strip_suffix(')'))
        .ok_or_else(|| AppError::GitEffectUnknown("Git did not name the dropped stash".into()))?;
    if gone == oid {
        return Ok(());
    }
    let restored = change(workspace, &["stash", "store", "-m", "Restored stash", gone]).await?;
    ensure_success(&restored)?;
    Err(AppError::InvalidRequest(
        "The stashes changed meanwhile. Nothing was dropped".into(),
    ))
}

async fn position(workspace: &Workspace, oid: &str) -> AppResult<usize> {
    list_stashes(workspace)
        .await?
        .stashes
        .iter()
        .position(|stash| stash.oid == oid)
        .ok_or_else(|| AppError::InvalidRequest("This stash no longer exists".into()))
}

async fn newest_stash(workspace: &Workspace) -> AppResult<Vec<u8>> {
    let args = ["rev-parse", "--verify", "--quiet", "refs/stash"];
    Ok(run_git(workspace, &args, crate::oid::MAX_GIT_OID_BYTES)
        .await?
        .stdout)
}

async fn change(workspace: &Workspace, args: &[&str]) -> AppResult<GitOutput> {
    let policy = GitProcessPolicy::mutation(budget::WHOLE_WORKTREE);
    run_git_with_policy(workspace, args, MAX_OUTPUT_BYTES, policy).await
}

async fn has_conflicts(workspace: &Workspace) -> AppResult<bool> {
    let output = run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    ensure_success(&output)?;
    Ok(!output.stdout.is_empty())
}

async fn refuse_unfinished_work(workspace: &Workspace) -> AppResult<()> {
    if in_progress(workspace).await? != InProgress::default() || has_conflicts(workspace).await? {
        return Err(AppError::InvalidRequest(
            "Finish or abort the merge, rebase, cherry-pick or revert first".into(),
        ));
    }
    Ok(())
}

/// Git would bring back the other files first and then stop half way.
async fn refuse_untracked_in_the_way(workspace: &Workspace, oid: &str) -> AppResult<()> {
    let untracked = format!("{oid}^3");
    let args = ["ls-tree", "-r", "-z", "--name-only", &untracked];
    let output = run_git(workspace, &args, MAX_UNTRACKED_LIST_BYTES).await?;
    let in_the_way = output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .find(|path| !path.is_empty() && workspace.root().join(path).symlink_metadata().is_ok());
    in_the_way.map_or(Ok(()), |path| {
        Err(AppError::InvalidRequest(format!(
            "{path} already exists here. Move it away first. The stash is kept"
        )))
    })
}

async fn unfinished(workspace: &Workspace, output: &GitOutput) -> AppResult<StashApplied> {
    if has_conflicts(workspace).await? {
        return Ok(StashApplied::Conflicts);
    }
    if String::from_utf8_lossy(&output.stderr).contains("would be overwritten") {
        return Err(AppError::InvalidRequest(
            "Files you changed here are also in this stash. Commit or stash them first. The \
             stash is kept"
                .into(),
        ));
    }
    ensure_success(output)?;
    Ok(StashApplied::Complete)
}
