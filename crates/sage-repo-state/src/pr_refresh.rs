//! Turns due pull requests into batched `gh api graphql` calls — one per
//! repository per window, at most 20 numbers each, at most two `gh`
//! processes at once — and applies the results: a success replaces state, a
//! failure only records its classified reason and backs off.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use sage_core::time::now_millis;
use sage_workbench_store::{PullRequestRecord, PullRequestState};

use crate::{
    Inner, RepoStateEvent, RepoStateService,
    forge::{ForgeError, ForgeStatus, PrKey, graphql, is_known_non_github_host, parse_remote_url},
    prs::{BranchTarget, backoff, ttl},
    remote_url,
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
    spawn_batches(inner, keys, None, usize::MAX);
}

/// Fetches linked entries past their due time (all when `force`), plus the branch query.
pub(crate) fn refresh_due(inner: &Arc<Inner>, max_batches: usize, force: bool) {
    let now = Instant::now();
    let (keys, branch) = {
        let mut state = inner.prs.lock();
        let linked: Vec<PrKey> = state.links.values().flatten().cloned().collect();
        let keys = claim(&mut state.entries, linked, |due| force || due <= now);
        let branch_due =
            !state.branch_in_flight && (force || state.branch_due.is_none_or(|due| due <= now));
        let branch = state.branch.clone().filter(|_| branch_due);
        if branch.is_some() {
            state.branch_in_flight = true;
        }
        (keys, branch)
    };
    spawn_batches(inner, keys, branch, max_batches);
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
    branch: Option<BranchTarget>,
    max_batches: usize,
) {
    let mut groups: BTreeMap<RepoGroup, Vec<u64>> = BTreeMap::new();
    for key in keys {
        groups
            .entry((key.host, key.owner, key.repo))
            .or_default()
            .push(key.number);
    }
    let branch_group = branch.as_ref().map(|t| {
        (
            t.remote.host.clone(),
            t.remote.owner.clone(),
            t.remote.repo.clone(),
        )
    });
    if let Some(group) = &branch_group {
        groups.entry(group.clone()).or_default();
    }
    let compact_repos = inner.prs.lock().compact_repos.clone();
    let mut requests = Vec::new();
    for ((host, owner, repo), numbers) in groups {
        let include_body = !compact_repos.contains(&(host.clone(), owner.clone(), repo.clone()));
        let chunks: Vec<Vec<u64>> = if numbers.is_empty() {
            vec![Vec::new()]
        } else {
            numbers
                .chunks(graphql::MAX_ALIASES)
                .map(<[u64]>::to_vec)
                .collect()
        };
        let mut first = true;
        for numbers in chunks {
            let wants_branch = first
                && branch_group.as_ref() == Some(&(host.clone(), owner.clone(), repo.clone()));
            first = false;
            requests.push(graphql::BatchRequest {
                host: host.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                numbers,
                branch: branch
                    .as_ref()
                    .filter(|_| wants_branch)
                    .map(|t| t.branch.clone()),
                include_body,
            });
        }
    }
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
    let blocked = match inner.forge.ensure(&inner.gh, &request.host, now).await {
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
        None => match request.run(&inner.gh, now).await {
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
        let branch_matches = request.branch.is_some()
            && state.branch.as_ref().is_some_and(|t| {
                t.remote.host == request.host
                    && t.remote.owner == request.owner
                    && t.remote.repo == request.repo
                    && Some(t.branch.as_str()) == request.branch.as_deref()
            });
        match result {
            Ok(outcome) => {
                if outcome.compact_fallback {
                    state.note_compact_repo(&request.host, &request.owner, &request.repo);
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
                if branch_matches {
                    match outcome.branch {
                        graphql::BranchFetch::Ok(records) => {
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
                            state.branch_keys = admitted;
                            state.branch_due = Some(now + Duration::from_secs(120));
                        }
                        graphql::BranchFetch::Failed => {
                            state.branch_due = Some(now + backoff(1));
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
                if branch_matches {
                    state.branch_due = Some(now + retry_after(&error, 1, now_ms));
                }
            }
        }
        if request.branch.is_some() {
            state.branch_in_flight = false;
        }
        // The target changed mid-flight: fetch the new one now, not in 120 s.
        retrigger_branch = request.branch.is_some() && !branch_matches && state.branch.is_some();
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
    if request.branch.is_some() {
        state.branch_in_flight = false;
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

impl RepoStateService {
    /// Shows `project_id`'s current-branch pull requests while subscribed
    /// (`None` unsubscribes). The query rides the next batched window.
    pub fn subscribe_branch_pull_requests(&self, project_id: Option<&str>) {
        let inner = Arc::clone(self.inner());
        let (generation, was_subscribed) = {
            let mut state = inner.prs.lock();
            state.branch_sub_gen = state.branch_sub_gen.wrapping_add(1);
            let was_subscribed = state.branch.is_some();
            if project_id.is_none() {
                state.branch = None;
                state.branch_keys.clear();
                state.branch_due = None;
            }
            (state.branch_sub_gen, was_subscribed)
        };
        let Some(project_id) = project_id.map(str::to_owned) else {
            if was_subscribed {
                inner.emit(RepoStateEvent::PullRequestsChanged);
            }
            return;
        };
        let snapshot = self.snapshot(&project_id);
        self.inner().runtime.spawn_blocking(move || {
            let target = snapshot.and_then(|snap| branch_target(&inner, &snap));
            let changed = {
                let mut state = inner.prs.lock();
                if state.branch_sub_gen != generation {
                    return;
                }
                let changed = state.branch != target;
                if changed {
                    state.branch = target;
                    state.branch_keys.clear();
                    state.branch_due = None;
                }
                changed
            };
            if changed {
                inner.emit(RepoStateEvent::PullRequestsChanged);
            }
            refresh_due(&inner, usize::MAX, false);
        });
    }
}

fn branch_target(inner: &Inner, snapshot: &crate::ProjectRepoSnapshot) -> Option<BranchTarget> {
    let roots = (inner.roots)(&snapshot.project_id).ok()?;
    snapshot.status.roots.iter().find_map(|status| {
        let branch = status.branch.clone()?;
        let root = roots.iter().find(|r| r.root_id == status.root_id)?;
        let remote_name = status
            .upstream
            .as_deref()
            .and_then(|upstream| upstream.split('/').next())
            .unwrap_or("origin");
        let url =
            remote_url(&root.path, remote_name).or_else(|| remote_url(&root.path, "origin"))?;
        Some(BranchTarget {
            project_id: snapshot.project_id.clone(),
            remote: parse_remote_url(&url)?,
            branch,
        })
    })
}
