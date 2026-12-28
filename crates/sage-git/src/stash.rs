//! Stashes are named by their commit, never by position, because another
//! program can add or drop one at any time.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{
    GitOutput, GitProcessPolicy, budget, ensure_success,
    history::admit_subject,
    in_progress::{InProgress, in_progress},
    oid::MAX_GIT_OID_BYTES,
    workspace::{run_git, run_git_with_policy},
};

const MAX_STASHES: usize = 200;
const LIST_COUNT: &str = "-n201";
const MAX_STASH_LIST_BYTES: usize = 1024 * 1024;
const MAX_PATH_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stash {
    pub oid: String,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashList {
    pub stashes: Vec<Stash>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StashApplied {
    Complete,
    /// The files came back, but not which of the changes were staged.
    NotStaged,
    /// Everything came back, but the stash could not be dropped.
    StillListed,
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
    let head = ["rev-parse", "--verify", "--quiet", "HEAD"];
    if !run_git(workspace, &head, MAX_GIT_OID_BYTES)
        .await?
        .succeeded()
    {
        return Err(AppError::InvalidRequest(
            "Make a first commit before you stash".into(),
        ));
    }
    let before = list_stashes(workspace).await?;
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if let Some(message) = &message {
        args.extend(["-m", message]);
    }
    let saved = change(workspace, &args).await?;
    if list_stashes(workspace).await? != before {
        return ensure_success(&saved).map_err(|error| {
            AppError::GitEffectUnknown(format!("the stash was saved, but {error}"))
        });
    }
    ensure_success(&saved)?;
    // Saving the same changes twice within a second gives the same commit, so
    // an unchanged list alone does not mean that nothing was saved.
    if String::from_utf8_lossy(&saved.stdout).contains("No local changes to save") {
        return Err(AppError::InvalidRequest("There is nothing to stash".into()));
    }
    Ok(())
}

/// Brings the changes back and keeps the stash.
pub async fn apply_stash(workspace: &Workspace, oid: &str) -> AppResult<StashApplied> {
    position(workspace, oid).await?;
    refuse_unfinished_work(workspace).await?;
    refuse_what_git_would_leave_half_done(workspace, oid).await?;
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
    if applied != StashApplied::Complete {
        return Ok(applied);
    }
    match drop_stash(workspace, oid).await {
        Err(AppError::GitEffectUnknown(problem)) => Err(AppError::GitEffectUnknown(format!(
            "the changes came back, but {problem}"
        ))),
        Ok(()) => Ok(StashApplied::Complete),
        Err(_) => match list_stashes(workspace).await {
            Ok(list) if list.stashes.iter().all(|stash| stash.oid != oid) && !list.truncated => {
                Ok(StashApplied::Complete)
            }
            _ => Ok(StashApplied::StillListed),
        },
    }
}

pub async fn drop_stash(workspace: &Workspace, oid: &str) -> AppResult<()> {
    drop_at(workspace, position(workspace, oid).await?, oid).await
}

/// Another program can add or drop a stash after `position` was read.
async fn drop_at(workspace: &Workspace, position: usize, oid: &str) -> AppResult<()> {
    let name = format!("stash@{{{position}}}");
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
    put_back(workspace, gone).await.map_err(|error| {
        AppError::GitEffectUnknown(format!(
            "another stash was dropped instead and could not be put back. Its commit is {gone}: {error}"
        ))
    })?;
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

async fn put_back(workspace: &Workspace, oid: &str) -> AppResult<()> {
    let args = ["show", "--no-patch", "--format=%s", oid];
    let subject = run_git(workspace, &args, MAX_OUTPUT_BYTES).await?;
    let message = admit_subject(subject.stdout.trim_ascii_end());
    ensure_success(&change(workspace, &["stash", "store", "-m", &message, oid]).await?)
}

async fn change(workspace: &Workspace, args: &[&str]) -> AppResult<GitOutput> {
    let policy = GitProcessPolicy::mutation(budget::UNTIL_DONE);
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

/// Git finds these only after it has reset the index or written some files.
async fn refuse_what_git_would_leave_half_done(workspace: &Workspace, oid: &str) -> AppResult<()> {
    let index = ["diff", "--cached", "--quiet", "--ita-visible-in-index"];
    if !run_git(workspace, &index, MAX_OUTPUT_BYTES)
        .await?
        .succeeded()
    {
        return Err(kept("Commit or unstage your staged changes first"));
    }
    let base = format!("{oid}^1");
    let diff = |from, to| {
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            from,
            to,
        ];
        async move { paths(workspace, &args).await }
    };
    let mut stashed = diff(&base, oid).await?;
    stashed.extend(diff(&base, &format!("{oid}^2")).await?);
    let edited = ["diff", "-z", "--name-only", "--no-renames", "--no-relative"];
    let edited = paths(workspace, &edited).await?;
    if let Some(path) = edited.intersection(&stashed).next() {
        return Err(kept(&format!(
            "You changed {path} here and it is also in this stash. Commit or stash it first"
        )));
    }
    let added = [
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        "--diff-filter=A",
        "HEAD",
        oid,
    ];
    let added = paths(workspace, &added).await?;
    let folders = stashed
        .iter()
        .flat_map(|path| parents_of(path))
        .collect::<HashSet<_>>();
    let mut missing = HashSet::new();
    for path in added.intersection(&stashed) {
        let becomes_file =
            folders.contains(path.as_str()) && has_no_new_files(workspace, path).await?;
        if !becomes_file && let Some(taken) = in_the_way(workspace, path, &stashed, &mut missing)? {
            return Err(already_exists(&taken));
        }
    }
    let parents = ["rev-list", "--parents", "--max-count=1", oid];
    let parents = run_git(workspace, &parents, MAX_OUTPUT_BYTES).await?;
    ensure_success(&parents)?;
    if parents.stdout.split(|byte| *byte == b' ').count() < 4 {
        return Ok(());
    }
    let untracked = format!("{oid}^3");
    let untracked = ["ls-tree", "-r", "-z", "--name-only", &untracked];
    for path in paths(workspace, &untracked).await? {
        if let Some(taken) = in_the_way(workspace, &path, &HashSet::new(), &mut missing)? {
            return Err(already_exists(&taken));
        }
    }
    Ok(())
}

fn kept(reason: &str) -> AppError {
    AppError::InvalidRequest(format!("{reason}. The stash is kept"))
}

fn already_exists(path: &str) -> AppError {
    kept(&format!("{path} already exists here. Move it away first"))
}

async fn paths(workspace: &Workspace, args: &[&str]) -> AppResult<HashSet<String>> {
    let output = run_git(workspace, args, MAX_PATH_LIST_BYTES).await?;
    ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "This stash or folder has too many changes to bring it back here".into(),
        ));
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            String::from_utf8(path.to_vec())
                .map_err(|_| kept("A file name here is not readable text"))
        })
        .collect()
}

fn parents_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

/// The file at `path`, or the file where `path` needs a folder. A parent in
/// `replaced` is a file that the stash itself turns into a folder. Folders that
/// are not there are kept in `missing`, so that Sage asks once for all their files.
fn in_the_way(
    workspace: &Workspace,
    path: &str,
    replaced: &HashSet<String>,
    missing: &mut HashSet<String>,
) -> AppResult<Option<String>> {
    let places = parents_of(path)
        .map(|parent| (parent, true))
        .chain([(path, false)]);
    for (place, is_parent) in places {
        if is_parent && missing.contains(place) {
            return Ok(None);
        }
        match workspace.root().join(place).symlink_metadata() {
            Ok(found) if is_parent && found.is_dir() => {}
            Ok(_) if is_parent && replaced.contains(place) => return Ok(None),
            Ok(_) => return Ok(Some(place.to_owned())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if is_parent {
                    missing.insert(place.to_owned());
                }
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

async fn has_no_new_files(workspace: &Workspace, folder: &str) -> AppResult<bool> {
    let folder = format!("{folder}/");
    let others = ["ls-files", "--others", "-z", "--", &folder];
    Ok(paths(workspace, &others).await?.is_empty())
}

async fn unfinished(workspace: &Workspace, output: &GitOutput) -> AppResult<StashApplied> {
    if has_conflicts(workspace).await? {
        return Ok(StashApplied::Conflicts);
    }
    ensure_success(output)?;
    Ok(StashApplied::Complete)
}

#[cfg(test)]
#[path = "stash_tests.rs"]
mod tests;
