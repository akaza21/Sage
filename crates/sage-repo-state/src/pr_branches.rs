//! Current-branch pull-request subscription resolution, target discovery, and
//! bounded LRU branch cache save/restore across A -> B -> A branch switches (#1434).

use std::{sync::Arc, time::Instant};

use crate::{
    Inner, ProjectRepoSnapshot, RepoStateEvent,
    forge::{graphql::PrFieldSet, parse_remote_url},
    pr_dedup::{BranchCacheKey, InFlightKey},
    pr_refresh,
    prs::{BranchSlot, BranchTarget, MAX_BATCHES_PER_TICK, MAX_BRANCH_TARGETS},
    remote_url,
};

pub(crate) fn subscribe_branch(
    inner: Arc<Inner>,
    project_id: Option<&str>,
    snapshot: Option<Arc<ProjectRepoSnapshot>>,
) {
    let now = Instant::now();
    let (generation, was_subscribed) = {
        let mut state = inner.prs.lock();
        state.branch_sub_gen = state.branch_sub_gen.wrapping_add(1);
        state.branch_desired_project = project_id.map(str::to_owned);
        let was_subscribed = !state.branches.is_empty();
        if project_id.is_none() {
            let old = std::mem::take(&mut state.branches);
            for slot in &old {
                state.stash_branch_slot(slot, now);
            }
        }
        (state.branch_sub_gen, was_subscribed)
    };
    if project_id.is_none() {
        if was_subscribed {
            inner.emit(RepoStateEvent::PullRequestsChanged);
        }
        return;
    }
    inner.runtime.clone().spawn_blocking(move || {
        let targets = snapshot
            .map(|snap| branch_targets(&inner, &snap))
            .unwrap_or_default();
        let hosts: Vec<String> = targets.iter().map(|t| t.remote.host.clone()).collect();
        let identities = pr_refresh::sync_identities_for_hosts(&inner, &hosts);
        let now = Instant::now();
        let has_targets = !targets.is_empty();
        let (changed, needs_refresh) = {
            let mut state = inner.prs.lock();
            if state.branch_sub_gen != generation {
                return;
            }
            let changed = !state.branches.iter().map(|s| &s.target).eq(targets.iter());
            let mut needs_fetch = false;
            if changed {
                let mut old = std::mem::take(&mut state.branches);
                let mut next = Vec::with_capacity(targets.len());
                for target in targets {
                    if let Some(i) = old.iter().position(|s| s.target == target) {
                        next.push(old.swap_remove(i));
                        continue;
                    }
                    let identity = identities.get(&target.remote.host).copied();
                    let restored = identity.and_then(|id| {
                        let cache_key = BranchCacheKey::new(
                            &target.remote.host,
                            &target.remote.owner,
                            &target.remote.repo,
                            id,
                            &target.branch,
                        );
                        let cached = state.dedup.get_fresh_branch(&cache_key, now)?;
                        cached
                            .keys
                            .iter()
                            .all(|k| state.entries.contains_key(k))
                            .then_some(cached)
                    });
                    if let Some(cached) = restored {
                        next.push(BranchSlot {
                            target,
                            keys: cached.keys,
                            total: cached.total,
                            due: Some(cached.due),
                            error: cached.error,
                            in_flight: false,
                        });
                        continue;
                    }
                    let covered = identity.is_some_and(|id| {
                        let flight_key = InFlightKey::for_branch(
                            &target.remote.host,
                            &target.remote.owner,
                            &target.remote.repo,
                            id,
                            &target.branch,
                        );
                        state.dedup.is_covered(&flight_key, PrFieldSet::Summary)
                    });
                    let mut slot = BranchSlot::new(target);
                    slot.in_flight = covered;
                    if !covered {
                        needs_fetch = true;
                    }
                    next.push(slot);
                }
                for dropped in &old {
                    state.stash_branch_slot(dropped, now);
                }
                state.branches = next;
            }
            (changed, needs_fetch && has_targets)
        };
        if changed {
            inner.emit(RepoStateEvent::PullRequestsChanged);
            if needs_refresh {
                pr_refresh::refresh_due(&inner, MAX_BATCHES_PER_TICK, false);
            }
        }
    });
}

fn branch_targets(inner: &Inner, snapshot: &ProjectRepoSnapshot) -> Vec<BranchTarget> {
    let Ok(roots) = (inner.roots)(&snapshot.project_id) else {
        return Vec::new();
    };
    let mut targets: Vec<BranchTarget> = Vec::new();
    for status in snapshot
        .status
        .roots
        .iter()
        .chain(&snapshot.status.child_repos)
    {
        if targets.len() >= MAX_BRANCH_TARGETS {
            break;
        }
        let Some(branch) = status
            .branch
            .as_deref()
            .filter(|b| !b.is_empty() && !b.ends_with(" (detached)"))
        else {
            continue;
        };
        let is_child_repo = status.state == sage_git::CHILD_REPOSITORY_STATE;
        let path = if is_child_repo {
            let Some((parent_id, child)) = sage_git::parse_child_root_id(&status.root_id) else {
                continue;
            };
            let Some(root) = roots.iter().find(|r| r.root_id == parent_id) else {
                continue;
            };
            root.path.join(child)
        } else {
            let Some(root) = roots.iter().find(|r| r.root_id == status.root_id) else {
                continue;
            };
            root.path.clone()
        };
        let remote_name = status
            .upstream
            .as_deref()
            .and_then(|u| u.split('/').next())
            .unwrap_or("origin");
        let Some(remote) = remote_url(&path, remote_name)
            .or_else(|| remote_url(&path, "origin"))
            .and_then(|u| parse_remote_url(&u))
        else {
            continue;
        };
        let target = BranchTarget {
            project_id: snapshot.project_id.clone(),
            root_id: status.root_id.clone(),
            is_child_repo,
            remote,
            branch: branch.to_owned(),
        };
        if !targets
            .iter()
            .any(|t| t.remote == target.remote && t.branch == target.branch)
        {
            targets.push(target);
        }
    }
    targets
}
