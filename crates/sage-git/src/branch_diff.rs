use std::collections::HashSet;
use std::time::Instant;

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_workspace::Workspace;
use serde::{Deserialize, Serialize};

use crate::branch_diff_parse::{
    collect_diff_entries, collect_tracked_entries, parse_oid_output, valid_ref_arg,
};
use crate::parse::MAX_CHANGES;
use crate::{RepositoryBoundary, repository_boundary, repository_diff_base, run_git};

pub const MAX_BRANCH_DIFF_FILES_PER_ROOT: usize = MAX_CHANGES;
pub const MAX_BRANCH_DIFF_ROOTS: usize = 32;
const MAX_FOR_EACH_REF_BYTES: usize = 16 * 1024;

/// What `head` changed since it left `base`, as one argument for `git diff`.
pub(crate) fn since_base(base: &str, head: &str) -> AppResult<String> {
    if !valid_ref_arg(base) || !valid_ref_arg(head) {
        return Err(AppError::InvalidRequest("this is not a branch name".into()));
    }
    Ok(format!("{base}...{head}"))
}

/// The committed files that `head` changed since it left `base`, and whether some are left out.
pub async fn files_since_base(
    workspace: &Workspace,
    base: &str,
    head: &str,
) -> AppResult<(Vec<FileChange>, bool)> {
    let resource_of = |path: &str| {
        Some(ResourceRef {
            root_id: workspace.root_id().into(),
            relative_path: path.into(),
        })
    };
    let listed = collect_tracked_entries(workspace, &since_base(base, head)?, resource_of).await?;
    Ok((listed.changes, listed.truncated))
}

pub struct BranchDiffTarget {
    pub root_id: String,
    pub workspace: Result<Workspace, String>,
    pub preferred_base: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchDiffResolution {
    MergeBase,
    WorkingTreeFallback,
    EmptyTreeFallback,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BranchDiffGap {
    DetachedHead,
    UnbornBranch,
    MissingBaseRef { requested: Option<String> },
    NoCommonAncestor { base_ref: String },
    RepositoryUnavailable { reason: String },
    NumstatIncomplete,
    Truncated { limit: usize },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootBranchDiff {
    pub root_id: String,
    pub branch: Option<String>,
    pub head_oid: Option<String>,
    pub base_ref: Option<String>,
    pub merge_base_oid: Option<String>,
    pub resolution: BranchDiffResolution,
    pub changes: Vec<FileChange>,
    pub gaps: Vec<BranchDiffGap>,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRepoBranchDiff {
    pub roots: Vec<RootBranchDiff>,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

pub async fn multi_repo_branch_diff(targets: Vec<BranchDiffTarget>) -> MultiRepoBranchDiff {
    let started = Instant::now();
    let roots_truncated = targets.len() > MAX_BRANCH_DIFF_ROOTS;
    let bounded: Vec<BranchDiffTarget> = targets.into_iter().take(MAX_BRANCH_DIFF_ROOTS).collect();
    let mut results = vec![None; bounded.len()];
    let mut tasks = Vec::with_capacity(bounded.len());
    for (idx, target) in bounded.into_iter().enumerate() {
        let BranchDiffTarget {
            root_id,
            workspace,
            preferred_base,
        } = target;
        match workspace {
            Ok(ws) => tasks.push((
                idx,
                root_id,
                tokio::spawn(async move { root_branch_diff(&ws, preferred_base.as_deref()).await }),
            )),
            Err(reason) => {
                results[idx] = Some(unavailable_root(root_id, reason, 0));
            }
        }
    }
    for (idx, root_id, task) in tasks {
        results[idx] = Some(match task.await {
            Ok(diff) => diff,
            Err(err) => unavailable_root(root_id, format!("branch diff task failed: {err}"), 0),
        });
    }
    let roots: Vec<RootBranchDiff> = results.into_iter().flatten().collect();
    let truncated = roots_truncated || roots.iter().any(|r| r.truncated);
    MultiRepoBranchDiff {
        roots,
        truncated,
        elapsed_ms: elapsed(started),
    }
}

pub async fn root_branch_diff(
    workspace: &Workspace,
    preferred_base: Option<&str>,
) -> RootBranchDiff {
    let started = Instant::now();
    let root_id = workspace.root_id().to_owned();
    let boundary = match repository_boundary(workspace.root()).await {
        Ok(b) => b,
        Err(err) => return unavailable_root(root_id, err.public_message(), elapsed(started)),
    };
    if !matches!(boundary, RepositoryBoundary::Exact) {
        return unavailable_root(
            root_id,
            "selected root is not a Git repository top level".into(),
            elapsed(started),
        );
    }

    let (head_res, sym_res) = tokio::join!(
        run_git(
            workspace.root(),
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            256
        ),
        run_git(
            workspace.root(),
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            512
        ),
    );
    let head_out = match head_res {
        Ok(o) => o,
        Err(err) => return unavailable_root(root_id, err.public_message(), elapsed(started)),
    };
    let head_oid = parse_oid_output(&head_out);
    let branch = sym_res
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let mut gaps = Vec::new();
    let (base_ref, merge_base_oid, resolution, diff_target) = match head_oid.as_deref() {
        None => {
            gaps.push(BranchDiffGap::UnbornBranch);
            match repository_diff_base(workspace.root()).await {
                Ok(empty_tree) => (
                    None,
                    None,
                    BranchDiffResolution::EmptyTreeFallback,
                    empty_tree,
                ),
                Err(err) => {
                    return unavailable_root(root_id, err.public_message(), elapsed(started));
                }
            }
        }
        Some(_) => {
            if branch.is_none() {
                gaps.push(BranchDiffGap::DetachedHead);
            }
            resolve_base_and_merge_base(workspace, branch.as_deref(), preferred_base, &mut gaps)
                .await
        }
    };

    match collect_diff_entries(workspace, &diff_target).await {
        Ok(collected) => {
            if collected.numstat_incomplete {
                gaps.push(BranchDiffGap::NumstatIncomplete);
            }
            if collected.truncated {
                gaps.push(BranchDiffGap::Truncated {
                    limit: MAX_BRANCH_DIFF_FILES_PER_ROOT,
                });
            }
            RootBranchDiff {
                root_id,
                branch,
                head_oid,
                base_ref,
                merge_base_oid,
                resolution,
                changes: collected.changes,
                gaps,
                truncated: collected.truncated,
                elapsed_ms: elapsed(started),
            }
        }
        Err(err) => unavailable_root(root_id, err.public_message(), elapsed(started)),
    }
}

async fn resolve_base_and_merge_base(
    workspace: &Workspace,
    branch: Option<&str>,
    preferred_base: Option<&str>,
    gaps: &mut Vec<BranchDiffGap>,
) -> (Option<String>, Option<String>, BranchDiffResolution, String) {
    let base_ref = match preferred_base {
        Some(requested) => {
            if !valid_ref_arg(requested) {
                gaps.push(BranchDiffGap::MissingBaseRef {
                    requested: Some(requested.to_owned()),
                });
                return (
                    None,
                    None,
                    BranchDiffResolution::WorkingTreeFallback,
                    "HEAD".into(),
                );
            }
            let verify_target = format!("{requested}^{{commit}}");
            let ok = run_git(
                workspace.root(),
                &["rev-parse", "--verify", "--quiet", &verify_target],
                256,
            )
            .await
            .is_ok_and(|o| o.status.success());
            if ok {
                Some(requested.to_owned())
            } else {
                gaps.push(BranchDiffGap::MissingBaseRef {
                    requested: Some(requested.to_owned()),
                });
                None
            }
        }
        None => detect_base_ref(workspace, branch).await,
    };

    let Some(base) = base_ref else {
        if preferred_base.is_none() {
            gaps.push(BranchDiffGap::MissingBaseRef { requested: None });
        }
        return (
            None,
            None,
            BranchDiffResolution::WorkingTreeFallback,
            "HEAD".into(),
        );
    };

    let mb = run_git(workspace.root(), &["merge-base", &base, "HEAD"], 256).await;
    if let Some(oid) = mb.ok().and_then(|o| parse_oid_output(&o)) {
        (
            Some(base),
            Some(oid.clone()),
            BranchDiffResolution::MergeBase,
            oid,
        )
    } else {
        gaps.push(BranchDiffGap::NoCommonAncestor {
            base_ref: base.clone(),
        });
        (
            Some(base),
            None,
            BranchDiffResolution::WorkingTreeFallback,
            "HEAD".into(),
        )
    }
}

async fn detect_base_ref(workspace: &Workspace, branch: Option<&str>) -> Option<String> {
    let mut args = vec![
        "for-each-ref".to_owned(),
        "--format=%(refname)\t%(refname:short)\t%(symref:short)\t%(upstream:short)".to_owned(),
        "refs/remotes/origin/HEAD".to_owned(),
        "refs/remotes/origin/main".to_owned(),
        "refs/remotes/origin/master".to_owned(),
        "refs/heads/main".to_owned(),
        "refs/heads/master".to_owned(),
    ];
    let branch_full_ref = branch
        .filter(|b| valid_ref_arg(b))
        .map(|b| format!("refs/heads/{b}"));
    if let Some(ref full) = branch_full_ref {
        args.push(full.clone());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_git(workspace.root(), &arg_refs, MAX_FOR_EACH_REF_BYTES)
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut origin_head: Option<String> = None;
    let mut upstream: Option<String> = None;
    let mut existing: HashSet<String> = HashSet::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let full = parts.next().unwrap_or_default();
        let short = parts.next().unwrap_or_default();
        let symref = parts.next().unwrap_or_default();
        let up = parts.next().unwrap_or_default();
        if full == "refs/remotes/origin/HEAD" && !symref.is_empty() && valid_ref_arg(symref) {
            origin_head = Some(symref.to_owned());
        } else if !short.is_empty() {
            existing.insert(short.to_owned());
        }
        if branch_full_ref.as_deref() == Some(full) && !up.is_empty() && valid_ref_arg(up) {
            upstream = Some(up.to_owned());
        }
    }
    let mut candidates = Vec::new();
    if let Some(oh) = origin_head {
        candidates.push(oh);
    }
    for name in ["origin/main", "origin/master", "main", "master"] {
        if existing.contains(name) {
            candidates.push(name.to_owned());
        }
    }
    if let Some(up) = upstream {
        // Never treat a branch's own remote tracking ref (e.g. `origin/feat/x` for `feat/x`)
        // as the base branch: that would diff branch-vs-upstream instead of branch-vs-base.
        let tracks_self = branch.is_some_and(|b| {
            up.split_once('/')
                .is_some_and(|(_, remote_branch)| remote_branch == b)
        });
        if !tracks_self {
            candidates.push(up);
        }
    }
    candidates
        .into_iter()
        .find(|cand| branch != Some(cand.as_str()))
}

fn unavailable_root(root_id: String, reason: String, elapsed_ms: u64) -> RootBranchDiff {
    RootBranchDiff {
        root_id,
        branch: None,
        head_oid: None,
        base_ref: None,
        merge_base_oid: None,
        resolution: BranchDiffResolution::Unavailable,
        changes: Vec::new(),
        gaps: vec![BranchDiffGap::RepositoryUnavailable { reason }],
        truncated: false,
        elapsed_ms,
    }
}

fn elapsed(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}
