use std::{sync::Arc, time::Instant};

use sage_domain::repository::{ProjectRepositoryStatus, RootRepositoryStatus};
use sage_workspace::Workspace;

use crate::{
    child_repos::{discover_child_statuses, discover_child_statuses_staged},
    parse::{MAX_CHANGES, Need, change_need},
    status::{complete_deferred_status, status, status_fast},
    status_coalesce::{
        DeferredRootWork, StagedProjectStatus, apply_child_status_enrichment,
        apply_status_enrichment,
    },
};

const MAX_CONCURRENT_ROOTS: usize = 4;

pub async fn project_status(
    roots: Vec<(String, Result<Workspace, String>)>,
) -> ProjectRepositoryStatus {
    let started = Instant::now();
    let mut results: Vec<Option<(RootRepositoryStatus, Vec<RootRepositoryStatus>)>> =
        vec![None; roots.len()];
    let mut tasks = Vec::with_capacity(roots.len());
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_ROOTS));
    for (index, (root_id, workspace)) in roots.into_iter().enumerate() {
        match workspace {
            Ok(workspace) => {
                let semaphore = Arc::clone(&semaphore);
                tasks.push((
                    index,
                    root_id,
                    tokio::spawn(async move {
                        let permit = Arc::clone(&semaphore).acquire_owned().await;
                        let res = status(&workspace).await;
                        drop(permit);
                        match res {
                            Ok(st) if st.state == "notRepository" && st.message.is_none() => {
                                let children =
                                    discover_child_statuses(&workspace, &semaphore).await;
                                Ok((st, children))
                            }
                            other => other.map(|st| (st, Vec::new())),
                        }
                    }),
                ));
            }
            Err(message) => {
                results[index] = Some((
                    RootRepositoryStatus::unavailable(root_id, message),
                    Vec::new(),
                ));
            }
        }
    }
    for (index, root_id, task) in tasks {
        results[index] = Some(match task.await {
            Ok(Ok(pair)) => pair,
            Ok(Err(error)) => (
                RootRepositoryStatus::unavailable(root_id, error.public_message()),
                Vec::new(),
            ),
            Err(error) => (
                RootRepositoryStatus::unavailable(
                    root_id,
                    format!("Git status task failed: {error}"),
                ),
                Vec::new(),
            ),
        });
    }
    let mut roots = Vec::with_capacity(results.len());
    let mut child_repos = Vec::new();
    for (root, children) in results.into_iter().flatten() {
        roots.push(root);
        child_repos.extend(children);
    }
    share_change_budget(&mut roots, &mut child_repos);
    ProjectRepositoryStatus {
        truncated: roots.iter().chain(&child_repos).any(|root| root.truncated),
        roots,
        child_repos,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

pub async fn project_status_staged(
    roots: Vec<(String, Result<Workspace, String>)>,
) -> StagedProjectStatus {
    let started = Instant::now();
    let mut results = vec![None; roots.len()];
    let mut tasks = Vec::with_capacity(roots.len());
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_ROOTS));
    for (index, (root_id, workspace)) in roots.into_iter().enumerate() {
        match workspace {
            Ok(workspace) => {
                let semaphore = Arc::clone(&semaphore);
                tasks.push((
                    index,
                    root_id,
                    tokio::spawn(async move {
                        let permit = Arc::clone(&semaphore).acquire_owned().await;
                        let res = status_fast(&workspace).await;
                        drop(permit);
                        match res {
                            Ok((st, deferred))
                                if st.state == "notRepository" && st.message.is_none() =>
                            {
                                let children =
                                    discover_child_statuses_staged(&workspace, &semaphore).await;
                                Ok((st, deferred.map(|w| (workspace, w)), children))
                            }
                            Ok((st, deferred)) => {
                                Ok((st, deferred.map(|w| (workspace, w)), Vec::new()))
                            }
                            Err(error) => Err(error),
                        }
                    }),
                ));
            }
            Err(message) => {
                results[index] = Some((
                    RootRepositoryStatus::unavailable(root_id, message),
                    None,
                    Vec::new(),
                ));
            }
        }
    }
    for (index, root_id, task) in tasks {
        results[index] = Some(match task.await {
            Ok(Ok(triple)) => triple,
            Ok(Err(error)) => (
                RootRepositoryStatus::unavailable(root_id, error.public_message()),
                None,
                Vec::new(),
            ),
            Err(error) => (
                RootRepositoryStatus::unavailable(
                    root_id,
                    format!("Git status task failed: {error}"),
                ),
                None,
                Vec::new(),
            ),
        });
    }
    let mut out_roots = Vec::with_capacity(results.len());
    let mut child_repos = Vec::new();
    let mut deferred = Vec::new();
    for (root, root_deferred, children) in results.into_iter().flatten() {
        let root_index = out_roots.len();
        out_roots.push(root);
        if let Some((workspace, work)) = root_deferred {
            deferred.push(DeferredRootWork {
                is_child: false,
                index: root_index,
                child_prefix: None,
                workspace,
                work,
            });
        }
        for (child, child_deferred) in children {
            let child_index = child_repos.len();
            child_repos.push(child);
            if let Some((workspace, name, work)) = child_deferred {
                deferred.push(DeferredRootWork {
                    is_child: true,
                    index: child_index,
                    child_prefix: Some(name),
                    workspace,
                    work,
                });
            }
        }
    }
    share_change_budget(&mut out_roots, &mut child_repos);
    StagedProjectStatus {
        status: ProjectRepositoryStatus {
            truncated: out_roots
                .iter()
                .chain(&child_repos)
                .any(|root| root.truncated),
            roots: out_roots,
            child_repos,
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
        deferred,
    }
}

pub async fn complete_project_deferred_status(
    mut status: ProjectRepositoryStatus,
    deferred: Vec<DeferredRootWork>,
) -> ProjectRepositoryStatus {
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_ROOTS));
    let mut tasks = Vec::with_capacity(deferred.len());
    for item in deferred {
        let semaphore = Arc::clone(&semaphore);
        tasks.push(tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let res = complete_deferred_status(&item.workspace, &item.work).await;
            (item.is_child, item.index, item.child_prefix, res)
        }));
    }
    for task in tasks {
        if let Ok((is_child, index, child_prefix, Ok(enrichment))) = task.await {
            if is_child {
                if let (Some(child), Some(prefix)) =
                    (status.child_repos.get_mut(index), child_prefix.as_deref())
                {
                    apply_child_status_enrichment(child, prefix, enrichment);
                }
            } else if let Some(root) = status.roots.get_mut(index) {
                apply_status_enrichment(root, enrichment);
            }
        }
    }
    status.truncated = status
        .roots
        .iter()
        .chain(&status.child_repos)
        .any(|root| root.truncated);
    status
}

fn share_change_budget(
    roots: &mut [RootRepositoryStatus],
    child_repos: &mut [RootRepositoryStatus],
) {
    let count = |root: &RootRepositoryStatus, wanted: fn(Need) -> bool| {
        let needs = root.changes.iter().map(change_need);
        needs.filter(|need| wanted(*need)).count()
    };
    let conflicts: Vec<_> = roots
        .iter()
        .chain(child_repos.iter())
        .map(|root| count(root, |need| need == Need::Conflict))
        .collect();
    let others: Vec<_> = roots
        .iter()
        .chain(child_repos.iter())
        .map(|root| count(root, |need| need != Need::Conflict))
        .collect();
    let conflicts = fair_shares(&conflicts, MAX_CHANGES);
    let others = fair_shares(&others, MAX_CHANGES - conflicts.iter().sum::<usize>());
    for ((root, conflicts), others) in roots
        .iter_mut()
        .chain(child_repos.iter_mut())
        .zip(conflicts)
        .zip(others)
    {
        let staged = count(root, |need| need == Need::Staged).min(others);
        let mut left = [conflicts, staged, others - staged];
        let before = root.changes.len();
        root.changes.retain(|change| {
            let left = &mut left[change_need(change) as usize];
            let is_kept = *left > 0;
            *left -= usize::from(is_kept);
            is_kept
        });
        if root.changes.len() < before {
            root.truncated = true;
            root.changes_overflowed = true;
        }
    }
}

fn fair_shares(wanted: &[usize], mut budget: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..wanted.len()).collect();
    order.sort_by_key(|place| wanted[*place]);
    let mut shares = vec![0; wanted.len()];
    for (done, place) in order.into_iter().enumerate() {
        shares[place] = wanted[place].min(budget.div_ceil(wanted.len() - done));
        budget -= shares[place];
    }
    shares
}
