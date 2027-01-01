//! Hidden Git workspace tree checkpoints (`refs/sage/checkpoints/*`) using temporary
//! `GIT_INDEX_FILE` isolation so `.git/index`, `HEAD`, and `git stash` are never mutated.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use sage_core::error::{AppError, AppResult};
use sage_workspace::{RootIdentity, Workspace};

use crate::{
    GitProcessPolicy, RepositoryBoundary, budget, ensure_success, in_progress,
    oid::{MAX_GIT_OID_BYTES, admit_oid, bounded_oid},
    workspace::{repository_boundary, run_git, run_git_with_policy},
};

pub const MAX_CHECKPOINT_REFS: usize = 100;
pub const CHECKPOINT_REF_PREFIX: &str = "refs/sage/checkpoints/";

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_REF_LIST_BYTES: usize = 256 * 1024;
const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
const MAX_SUFFIX_BYTES: usize = 200;

static NEXT_INDEX_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedCheckpoint {
    pub checkpoint_ref: String,
    pub tree_oid: String,
    pub head_oid: Option<String>,
    pub pruned_refs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointFileStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDiffEntry {
    pub status: CheckpointFileStatus,
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointRestorePlan {
    pub planned_files: Vec<CheckpointDiffEntry>,
    pub user_modified_files: Vec<String>,
    pub conflicts: Vec<String>,
    pub too_large: bool,
}

struct TempIndexGuard(PathBuf);

impl TempIndexGuard {
    fn new() -> Self {
        let seq = NEXT_INDEX_SEQ.fetch_add(1, Ordering::Relaxed);
        let now = sage_core::time::now_millis().max(0);
        let name = format!("sage-cp-{}-{now}-{seq}.idx", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_os_string();
        lock.push(".lock");
        let _ = fs::remove_file(PathBuf::from(lock));
    }
}

fn invalid(msg: &str) -> AppError {
    AppError::InvalidRequest(msg.into())
}

fn git_err(msg: &str) -> AppError {
    AppError::Git(msg.into())
}

async fn run_ok(ws: &Workspace, args: &[&str], policy: GitProcessPolicy) -> AppResult<()> {
    ensure_success(&run_git_with_policy(ws, args, MAX_OUTPUT_BYTES, policy).await?)
}

async fn run_oid(
    ws: &Workspace,
    args: &[&str],
    policy: GitProcessPolicy,
    label: &str,
) -> AppResult<String> {
    let out = run_git_with_policy(ws, args, MAX_GIT_OID_BYTES, policy).await?;
    ensure_success(&out)?;
    bounded_oid(&out, label)
}

fn validate_ref_suffix(suffix: &str) -> AppResult<String> {
    let ok = !suffix.is_empty()
        && suffix.len() <= MAX_SUFFIX_BYTES
        && !suffix.starts_with('.')
        && !suffix.ends_with('.')
        && !suffix.ends_with(".lock")
        && !suffix.contains("..")
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !ok {
        return Err(invalid("invalid checkpoint ref suffix"));
    }
    Ok(format!("{CHECKPOINT_REF_PREFIX}{suffix}"))
}

fn validate_rel_path(rel: &str) -> AppResult<()> {
    let bad = rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel
            .split('/')
            .next()
            .is_none_or(|first| first.eq_ignore_ascii_case(".git"))
        || rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..");
    (!bad)
        .then_some(())
        .ok_or_else(|| invalid("invalid checkpoint relative path"))
}

async fn checkpoint_eligible(ws: &Workspace) -> AppResult<bool> {
    if !matches!(repository_boundary(ws).await?, RepositoryBoundary::Exact)
        || in_progress::markers_present(ws)
            .await?
            .into_iter()
            .any(|p| p)
    {
        return Ok(false);
    }
    let root = ws.root().to_path_buf();
    let bisect = tokio::task::spawn_blocking(move || {
        crate::change_stamp::git_dirs(&root)
            .is_some_and(|(dir, _)| fs::symlink_metadata(dir.join("BISECT_LOG")).is_ok())
    })
    .await
    .map_err(|e| AppError::Io(std::io::Error::other(e)))?;
    Ok(!bisect)
}

async fn head_oid(ws: &Workspace) -> AppResult<Option<String>> {
    let args = ["rev-parse", "--verify", "--quiet", "HEAD"];
    let out = run_git(ws, &args, MAX_GIT_OID_BYTES).await?;
    out.succeeded()
        .then(|| bounded_oid(&out, "HEAD"))
        .transpose()
}

async fn write_working_tree_oid(ws: &Workspace, head: Option<&str>) -> AppResult<String> {
    let tmp = TempIndexGuard::new();
    let policy = GitProcessPolicy::read(budget::MUTATION).with_index_file(tmp.0.clone());
    if let Some(oid) = head {
        run_ok(ws, &["read-tree", oid], policy.clone()).await?;
    }
    run_ok(ws, &["add", "-A", "--", "."], policy.clone()).await?;
    run_oid(ws, &["write-tree"], policy, "checkpoint tree").await
}

async fn prune_excess_refs(ws: &Workspace) -> AppResult<Vec<String>> {
    let args = [
        "for-each-ref",
        "--sort=refname",
        "--sort=creatordate",
        "--format=%(refname)",
        CHECKPOINT_REF_PREFIX,
    ];
    let out = run_git(ws, &args, MAX_REF_LIST_BYTES).await?;
    ensure_success(&out)?;
    let text =
        std::str::from_utf8(&out.stdout).map_err(|_| git_err("checkpoint ref list not UTF-8"))?;
    let refs: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(CHECKPOINT_REF_PREFIX))
        .collect();
    if refs.len() <= MAX_CHECKPOINT_REFS {
        return Ok(Vec::new());
    }
    let mut pruned = Vec::with_capacity(refs.len() - MAX_CHECKPOINT_REFS);
    for old_ref in &refs[..refs.len() - MAX_CHECKPOINT_REFS] {
        let p = GitProcessPolicy::checkpoint_mutation(budget::MUTATION);
        if run_git_with_policy(ws, &["update-ref", "-d", old_ref], MAX_OUTPUT_BYTES, p)
            .await?
            .succeeded()
        {
            pruned.push((*old_ref).to_owned());
        }
    }
    Ok(pruned)
}

pub async fn capture_checkpoint(
    workspace: &Workspace,
    ref_suffix: &str,
) -> AppResult<Option<CapturedCheckpoint>> {
    let checkpoint_ref = validate_ref_suffix(ref_suffix)?;
    if !checkpoint_eligible(workspace).await? {
        return Ok(None);
    }
    let head = head_oid(workspace).await?;
    let tree_oid = write_working_tree_oid(workspace, head.as_deref()).await?;
    let policy = GitProcessPolicy::checkpoint_mutation(budget::MUTATION);
    let args: &[&str] = match head.as_deref() {
        Some(p) => &[
            "commit-tree",
            &tree_oid,
            "-p",
            p,
            "-m",
            "sage turn checkpoint",
        ],
        None => &["commit-tree", &tree_oid, "-m", "sage turn checkpoint"],
    };
    let commit_oid = run_oid(workspace, args, policy.clone(), "checkpoint commit").await?;
    run_ok(
        workspace,
        &["update-ref", &checkpoint_ref, &commit_oid],
        policy,
    )
    .await?;
    let pruned_refs = prune_excess_refs(workspace).await?;
    Ok(Some(CapturedCheckpoint {
        checkpoint_ref,
        tree_oid,
        head_oid: head,
        pruned_refs,
    }))
}

pub async fn snapshot_working_tree_oid(workspace: &Workspace) -> AppResult<Option<String>> {
    if !checkpoint_eligible(workspace).await? {
        return Ok(None);
    }
    let head = head_oid(workspace).await?;
    Ok(Some(
        write_working_tree_oid(workspace, head.as_deref()).await?,
    ))
}

pub async fn diff_trees(
    workspace: &Workspace,
    from_tree_oid: &str,
    to_tree_oid: &str,
    max_files: usize,
) -> AppResult<Option<Vec<CheckpointDiffEntry>>> {
    admit_oid(from_tree_oid)?;
    admit_oid(to_tree_oid)?;
    if from_tree_oid == to_tree_oid {
        return Ok(Some(Vec::new()));
    }
    let args = [
        "diff-tree",
        "-r",
        "--no-renames",
        "--name-status",
        "-z",
        from_tree_oid,
        to_tree_oid,
    ];
    let out = run_git(workspace, &args, MAX_DIFF_BYTES).await?;
    ensure_success(&out)?;
    if out.stdout_truncated {
        return Ok(None);
    }
    let mut parts: Vec<&[u8]> = out.stdout.split(|b| *b == 0).collect();
    if parts.last().is_some_and(|s| s.is_empty()) {
        parts.pop();
    }
    if !parts.len().is_multiple_of(2) {
        return Err(git_err("unexpected diff-tree -z output"));
    }
    if parts.len() / 2 > max_files {
        return Ok(None);
    }
    parts
        .chunks_exact(2)
        .map(|pair| {
            let status = match pair[0].first().copied() {
                Some(b'A') => CheckpointFileStatus::Added,
                Some(b'D') => CheckpointFileStatus::Deleted,
                _ => CheckpointFileStatus::Modified,
            };
            let path = std::str::from_utf8(pair[1])
                .map_err(|_| git_err("non-UTF-8 path in checkpoint diff"))?
                .to_owned();
            Ok(CheckpointDiffEntry { status, path })
        })
        .collect::<AppResult<Vec<_>>>()
        .map(Some)
}

fn delete_added_files(root: &Path, id: RootIdentity, paths: &[String]) -> AppResult<()> {
    if sage_workspace::root_identity_path(root)? != id {
        return Err(invalid(
            "workspace root identity changed before checkpoint restore",
        ));
    }
    'file: for rel in paths {
        let parts: Vec<&str> = rel.split('/').collect();
        let Some((name, parents)) = parts.split_last() else {
            continue;
        };
        let mut dir = root.to_path_buf();
        for seg in parents {
            dir.push(seg);
            match fs::symlink_metadata(&dir) {
                Ok(m) if !m.file_type().is_symlink() && m.is_dir() => {}
                Ok(_) => return Err(invalid("refusing symlink escape")),
                Err(e) if e.kind() == ErrorKind::NotFound => continue 'file,
                Err(e) => return Err(e.into()),
            }
        }
        let target = dir.join(name);
        match fs::symlink_metadata(&target) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {
                return Err(invalid("refusing to delete directory as checkpoint file"));
            }
            Ok(_) => fs::remove_file(&target)?,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
        while dir != root && fs::remove_dir(&dir).is_ok() {
            let Some(p) = dir.parent() else { break };
            dir = p.to_path_buf();
        }
    }
    Ok(())
}

pub async fn restore_checkpoint_tree(
    workspace: &Workspace,
    target_tree_oid: &str,
    current_tree_oid: &str,
    max_files: usize,
) -> AppResult<Vec<String>> {
    admit_oid(target_tree_oid)?;
    admit_oid(current_tree_oid)?;
    let Some(entries) = diff_trees(workspace, target_tree_oid, current_tree_oid, max_files).await?
    else {
        return Err(AppError::ResourceLimit(
            "Too many files changed to check them all.".into(),
        ));
    };
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let (mut to_restore, mut to_delete, mut all) =
        (Vec::new(), Vec::new(), Vec::with_capacity(entries.len()));
    for entry in entries {
        validate_rel_path(&entry.path)?;
        all.push(entry.path.clone());
        match entry.status {
            CheckpointFileStatus::Added => to_delete.push(entry.path),
            CheckpointFileStatus::Modified | CheckpointFileStatus::Deleted => {
                to_restore.push(entry.path);
            }
        }
    }
    workspace.ensure_root_identity()?;
    if !to_delete.is_empty() {
        let (root, id) = (workspace.root().to_path_buf(), workspace.root_identity());
        tokio::task::spawn_blocking(move || delete_added_files(&root, id, &to_delete))
            .await
            .map_err(|e| AppError::Io(std::io::Error::other(e)))??;
    }
    if !to_restore.is_empty() {
        let tmp = TempIndexGuard::new();
        let read_p = GitProcessPolicy::checkpoint_mutation(budget::UNTIL_DONE)
            .with_index_file(tmp.0.clone());
        run_ok(workspace, &["read-tree", target_tree_oid], read_p).await?;
        let mut stdin = Vec::new();
        for p in &to_restore {
            stdin.extend_from_slice(p.as_bytes());
            stdin.push(0);
        }
        let co_p = GitProcessPolicy::mutation(budget::UNTIL_DONE)
            .with_index_file(tmp.0.clone())
            .with_stdin(stdin);
        run_ok(workspace, &["checkout-index", "-f", "-z", "--stdin"], co_p).await?;
    }
    Ok(all)
}
