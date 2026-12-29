//! Turns due pull requests into batched `gh api graphql` calls — one per
//! repository per window, at most 20 numbers each, at most two `gh`
//! processes at once — and applies the results: a success replaces state, a
//! failure only records its classified reason and backs off.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use sage_core::time::now_millis;
use sage_workbench_store::{PullRequestRecord, PullRequestState};

use crate::{
    Inner, RepoStateEvent,
    forge::{ForgeError, ForgeStatus, PrKey, graphql, is_known_non_github_host},
    prs::{BranchTarget, backoff, ttl},
};

type RepoGroup = (String, String, String);

/// Fetches `chat_id`'s links: all of them when `force`, else only due ones.
pub(crate) fn refresh_chat(inner: &Arc<Inner>, chat_id: &str, force: bool) {
    let now = Instant::now();
    let keys = {
        let mut state = inner.prs.lock();
        let linked = state.links.get(chat_id).cloned().unwrap_or_default();
        claim(&mut state.entries, linked, |due| force || due <= now)
    };
    spawn_batches(inner, keys, Vec::new(), usize::MAX);
}

/// Fetches linked entries past their due time (all when `force`), plus due branch queries.
pub(crate) fn refresh_due(inner: &Arc<Inner>, max_batches: usize, force: bool) {
    let now = Instant::now();
    let (keys, branches) = {
        let mut state = inner.prs.lock();
        let linked: Vec<PrKey> = state.links.values().flatten().cloned().collect();
        let keys = claim(&mut state.entries, linked, |due| force || due <= now);
        let mut branches = Vec::new();
        for slot in &mut state.branches {
            if !slot.in_flight && (force || slot.due.is_none_or(|due| due <= now)) {
                slot.in_flight = true;
                branches.push(slot.target.clone());
            }
        }
        (keys, branches)
    };
    spawn_batches(inner, keys, branches, max_batches);
}

fn claim(
    entries: &mut std::collections::HashMap<PrKey, crate::prs::PrEntry>,
    keys: Vec<PrKey>,
    due: impl Fn(Instant) -> bool,
) -> Vec<PrKey> {
    let mut claimed = Vec::new();
    for key in keys {
        if let Some(entry) = entries.get_mut(&key)
            && !entry.in_flight
            && due(entry.due)
            && !claimed.contains(&key)
        {
            entry.in_flight = true;
            claimed.push(key);
        }
    }
    claimed
}

fn spawn_batches(
    inner: &Arc<Inner>,
    keys: Vec<PrKey>,
    branches: Vec<BranchTarget>,
    max_batches: usize,
) {
    let mut groups: BTreeMap<RepoGroup, Vec<u64>> = BTreeMap::new();
    for key in keys {
        groups
            .entry((key.host, key.owner, key.repo))
            .or_default()
            .push(key.number);
    }
    let now = Instant::now();
    let (compact_repos, unfetched) = {
        let state = inner.prs.lock();
        let compact: HashSet<RepoGroup> = state
            .compact_repos
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(k, _)| k.clone())
            .collect();
        let unfetched: HashSet<PrKey> = state
            .entries
            .iter()
            .filter(|(_, e)| e.record.body_preview.is_none() && e.record.fetched_at_ms.is_none())
            .map(|(k, _)| k.clone())
            .collect();
        (compact, unfetched)
    };
    let mut requests = Vec::new();
    for ((host, owner, repo), numbers) in groups {
        let repo_compact = compact_repos.contains(&(host.clone(), owner.clone(), repo.clone()));
        for numbers in numbers.chunks(graphql::MAX_ALIASES) {
            let needs_initial_body = numbers.iter().any(|&number| {
                unfetched.contains(&PrKey {
                    host: host.clone(),
                    owner: owner.clone(),
                    repo: repo.clone(),
                    number,
                })
            });
            requests.push(graphql::BatchRequest {
                host: host.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                numbers: numbers.to_vec(),
                branch: None,
                include_body: !repo_compact || needs_initial_body,
            });
        }
    }
    for target in branches {
        let (host, owner, repo) = (target.remote.host, target.remote.owner, target.remote.repo);
        if let Some(req) = requests
            .iter_mut()
            .find(|r| r.branch.is_none() && r.host == host && r.owner == owner && r.repo == repo)
        {
            req.branch = Some(target.branch);
        } else {
            let repo_compact = compact_repos.contains(&(host.clone(), owner.clone(), repo.clone()));
            requests.push(graphql::BatchRequest {
                host,
                owner,
                repo,
                numbers: Vec::new(),
                branch: Some(target.branch),
                include_body: !repo_compact,
            });
        }
    }
    requests.sort_by_key(|req| req.branch.is_none());
    let (now_batch, deferred) = requests.split_at(requests.len().min(max_batches));
    for request in deferred {
        release(inner, request);
    }
    for request in now_batch.iter().cloned() {
        inner.runtime.spawn(execute(Arc::clone(inner), request));
    }
}

async fn execute(inner: Arc<Inner>, request: graphql::BatchRequest) {
    let now = now_millis();
    if is_known_non_github_host(&request.host) {
        let error = ForgeError::NonGitHubRemote {
            host: request.host.clone(),
        };
        return apply(&inner, &request, Err(error), now);
    }
    let Ok(_slot) = inner.prs.gh_slots.acquire().await else {
        return release(&inner, &request);
    };
    let gh = inner.gh();
    let blocked = match inner.forge.ensure(&gh, &request.host, now).await {
        ForgeStatus::Ready | ForgeStatus::Unknown => None,
        ForgeStatus::GhMissing => Some(ForgeError::GhMissing),
        ForgeStatus::NotAuthenticated => Some(ForgeError::NotAuthenticated),
        ForgeStatus::Offline => Some(ForgeError::Offline),
        ForgeStatus::RateLimited { reset_at_ms } => Some(ForgeError::RateLimited {
            reset_at_ms: Some(reset_at_ms),
        }),
        ForgeStatus::NonGitHubRemote => Some(ForgeError::NonGitHubRemote {
            host: request.host.clone(),
        }),
    };
    let result = match blocked {
        Some(error) => Err(error),
        None => match request.run(&gh, now).await {
            Some(res) => res,
            None => return release(&inner, &request),
        },
    };
    if let Err(error) = &result
        && let Some(status) = ForgeStatus::from_error(error, now)
    {
        inner.forge.set(&request.host, status);
    }
    apply(&inner, &request, result, now);
}

fn apply(
    inner: &Arc<Inner>,
    request: &graphql::BatchRequest,
    result: Result<graphql::BatchOutcome, ForgeError>,
    now_ms: i64,
) {
    let now = Instant::now();
    let mut successes = Vec::new();
    let mut failures = Vec::new();
    let retrigger_branch;
    {
        let mut state = inner.prs.lock();
        // A branch answer counts only for the target it was asked for.
        let branch_idx = request
            .branch
            .is_some()
            .then(|| state.branches.iter().position(|s| s.matches(request)))
            .flatten();
        match result {
            Ok(outcome) => {
                if outcome.compact_fallback {
                    state.note_compact_repo(&request.host, &request.owner, &request.repo, now);
                }
                let preserve_preview = !request.include_body || outcome.compact_fallback;
                for (number, fetch) in outcome.prs {
                    let key = key_of(request, number);
                    let Some(entry) = state.entries.get_mut(&key) else {
                        continue;
                    };
                    match fetch {
                        graphql::PrFetch::Found(record) => {
                            let mut next = *record;
                            if preserve_preview && next.body_preview.is_none() {
                                next.body_preview = entry.record.body_preview.clone();
                            }
                            entry.record = next;
                            entry.failures = 0;
                            entry.in_flight = false;
                            entry.due = now + ttl(entry.record.state);
                            successes.push((key, entry.record.clone()));
                        }
                        graphql::PrFetch::NotFound => {
                            entry.record = PullRequestRecord {
                                state: PullRequestState::NotFound,
                                last_error: None,
                                fetched_at_ms: Some(now_ms),
                                ..entry.record.clone()
                            };
                            entry.failures = 0;
                            entry.in_flight = false;
                            entry.due = now + ttl(entry.record.state);
                            successes.push((key, entry.record.clone()));
                        }
                        graphql::PrFetch::Transient(message) => {
                            entry.failures += 1;
                            entry.in_flight = false;
                            entry.record.last_error = Some(message);
                            entry.due = now + backoff(entry.failures);
                            failures.push((key, entry.record.clone()));
                        }
                    }
                }
                if let Some(idx) = branch_idx {
                    match outcome.branch {
                        graphql::BranchFetch::Ok { records, total } => {
                            let mut admitted = Vec::new();
                            for mut record in records {
                                let key = key_of(request, record.number);
                                if let Some(entry) = state.entries.get_mut(&key) {
                                    if preserve_preview && record.body_preview.is_none() {
                                        record.body_preview = entry.record.body_preview.clone();
                                    }
                                    entry.record = record;
                                    entry.failures = 0;
                                    entry.due = now + ttl(entry.record.state);
                                    successes.push((key.clone(), entry.record.clone()));
                                    admitted.push(key);
                                } else if state.admit(
                                    key.clone(),
                                    record,
                                    now + Duration::from_secs(120),
                                    true,
                                ) {
                                    admitted.push(key);
                                }
                            }
                            let slot = &mut state.branches[idx];
                            slot.keys = admitted;
                            slot.total = total;
                            slot.error = None;
                            slot.due = Some(now + Duration::from_secs(120));
                        }
                        graphql::BranchFetch::Failed => {
                            let slot = &mut state.branches[idx];
                            slot.due = Some(now + backoff(1));
                            slot.error = Some("GitHub gave no answer".into());
                        }
                        graphql::BranchFetch::Omitted => {}
                    }
                }
            }
            Err(error) => {
                let message = error.to_string();
                for number in &request.numbers {
                    let key = key_of(request, *number);
                    let Some(entry) = state.entries.get_mut(&key) else {
                        continue;
                    };
                    entry.failures += 1;
                    entry.in_flight = false;
                    entry.record.last_error = Some(message.clone());
                    entry.due = now + retry_after(&error, entry.failures, now_ms);
                    failures.push((key, entry.record.clone()));
                }
                if let Some(idx) = branch_idx {
                    let slot = &mut state.branches[idx];
                    slot.due = Some(now + retry_after(&error, 1, now_ms));
                    slot.error = Some(message);
                }
            }
        }
        if let Some(idx) = branch_idx {
            state.branches[idx].in_flight = false;
        }
        // The target changed mid-flight: fetch any unqueried replacement now, not in 120 s.
        retrigger_branch = request.branch.is_some()
            && branch_idx.is_none()
            && state
                .branches
                .iter()
                .any(|s| s.due.is_none() && !s.in_flight);
        successes.retain(|(key, _)| state.is_linked(key));
        failures.retain(|(key, _)| state.is_linked(key));
    }
    persist(inner, successes, failures);
    inner.emit(RepoStateEvent::PullRequestsChanged);
    if retrigger_branch {
        refresh_due(inner, usize::MAX, false);
    }
}

fn retry_after(error: &ForgeError, failures: u32, now_ms: i64) -> Duration {
    match error {
        ForgeError::RateLimited {
            reset_at_ms: Some(reset),
        } => Duration::from_millis(reset.saturating_sub(now_ms).max(1_000) as u64),
        ForgeError::NonGitHubRemote { .. } | ForgeError::NotFound => Duration::from_secs(24 * 3600),
        _ => backoff(failures),
    }
}

/// Unclaims entries a skipped request held.
fn release(inner: &Arc<Inner>, request: &graphql::BatchRequest) {
    let mut state = inner.prs.lock();
    for number in &request.numbers {
        if let Some(entry) = state.entries.get_mut(&key_of(request, *number)) {
            entry.in_flight = false;
        }
    }
    if request.branch.is_some()
        && let Some(slot) = state.branches.iter_mut().find(|s| s.matches(request))
    {
        slot.in_flight = false;
    }
}

fn persist(
    inner: &Arc<Inner>,
    successes: Vec<(PrKey, PullRequestRecord)>,
    failures: Vec<(PrKey, PullRequestRecord)>,
) {
    let Some(settings) = inner.settings.clone() else {
        return;
    };
    if successes.is_empty() && failures.is_empty() {
        return;
    }
    inner.runtime.spawn_blocking(move || {
        for (_, record) in successes {
            let _ = settings.upsert_pull_request(&record);
        }
        for (_, record) in failures {
            let error = record.last_error.clone().unwrap_or_default();
            let _ = settings.record_pull_request_error(&record, &error);
        }
    });
}

fn key_of(request: &graphql::BatchRequest, number: u64) -> PrKey {
    PrKey {
        host: request.host.clone(),
        owner: request.owner.clone(),
        repo: request.repo.clone(),
        number,
    }
}
