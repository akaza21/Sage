//! Turns due pull requests into batched `gh api graphql` calls — one per
//! repository per window, at most 20 numbers each, at most two `gh`
//! processes at once — with summary-only defaults, on-demand body previews,
//! keyed in-flight deduplication, and account-identity partitioning (#1434).

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Instant,
};

use sage_core::time::now_millis;
use sage_workbench_store::PullRequestState;

use crate::{
    Inner, RepoStateEvent,
    forge::{
        ForgeError, ForgeStatus, PrKey,
        graphql::{self, PrFieldSet},
        is_known_non_github_host,
    },
    pr_apply::{apply_batch_outcome, release_request},
    pr_dedup::InFlightKey,
    prs::BranchTarget,
};

type RepoIdentityGroup = (String, String, String, u64);

/// Synchronizes observed `GhConfig` account identities for `hosts`, purging
/// cached PR/branch/forge state (both RAM and SQLite) for any host whose account switched.
pub(crate) fn sync_identities_for_hosts(
    inner: &Arc<Inner>,
    hosts: &[String],
) -> HashMap<String, u64> {
    let gh = inner.gh();
    let mut identities = HashMap::with_capacity(hosts.len());
    for host in hosts {
        identities
            .entry(host.clone())
            .or_insert_with(|| gh.account_identity_fingerprint(host));
    }
    let mut switched = Vec::new();
    {
        let mut state = inner.prs.lock();
        for (host, &identity) in &identities {
            if state.ensure_host_identity(host, identity) {
                switched.push((host.clone(), identity));
            }
        }
    }
    if !switched.is_empty() {
        if let Some(settings) = inner.settings.as_ref() {
            let _gate = sage_core::sync::lock(&inner.prs.persist_gate);
            for (host, identity) in &switched {
                let _ = settings.clear_pull_request_metadata_for_host(host);
                let _ = settings.set_pull_request_host_identity(host, *identity);
            }
        }
        for (host, _) in &switched {
            inner.forge.clear_host(host);
        }
        inner.emit(RepoStateEvent::PullRequestsChanged);
    }
    identities
}

/// Synchronizes every host currently tracked in memory or persisted in SQLite
/// (e.g. after `set_gh_config`).
pub(crate) fn sync_all_identities(inner: &Arc<Inner>) {
    let mut hosts = inner.prs.lock().tracked_hosts();
    if let Some(settings) = inner.settings.as_ref()
        && let Ok(persisted) = settings.pull_request_host_identities()
        && !persisted.is_empty()
    {
        let mut state = inner.prs.lock();
        for (host, stored_id) in persisted {
            if state.dedup.current_identity(&host).is_none() {
                let _ = state.dedup.sync_host_identity(&host, stored_id);
            }
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    }
    if !hosts.is_empty() {
        let _ = sync_identities_for_hosts(inner, &hosts);
    }
}

/// Fetches `chat_id`'s links (summary-only): all of them when `force`, else only due ones.
pub(crate) fn refresh_chat(inner: &Arc<Inner>, chat_id: &str, force: bool) {
    let hosts: Vec<String> = {
        let state = inner.prs.lock();
        state
            .links
            .get(chat_id)
            .into_iter()
            .flatten()
            .map(|k| k.host.clone())
            .collect()
    };
    if hosts.is_empty() {
        return;
    }
    let identities = sync_identities_for_hosts(inner, &hosts);
    let now = Instant::now();
    let keys = {
        let mut state = inner.prs.lock();
        let linked = state.links.get(chat_id).cloned().unwrap_or_default();
        claim(&mut state, linked, &identities, |due| force || due <= now)
    };
    spawn_batches(inner, keys, Vec::new(), PrFieldSet::Summary, usize::MAX);
}

/// Fetches linked entries past their due time (all when `force`), plus due branch queries.
pub(crate) fn refresh_due(inner: &Arc<Inner>, max_batches: usize, force: bool) {
    let hosts = inner.prs.lock().tracked_hosts();
    if hosts.is_empty() {
        return;
    }
    let identities = sync_identities_for_hosts(inner, &hosts);
    let now = Instant::now();
    let (keys, branches) = {
        let mut state = inner.prs.lock();
        let linked: Vec<PrKey> = state.links.values().flatten().cloned().collect();
        let keys = claim(&mut state, linked, &identities, |due| force || due <= now);
        let mut branches = Vec::new();
        for idx in 0..state.branches.len() {
            let due_ok = force || state.branches[idx].due.is_none_or(|due| due <= now);
            if state.branches[idx].in_flight || !due_ok {
                continue;
            }
            let target = state.branches[idx].target.clone();
            let Some(&identity) = identities.get(&target.remote.host) else {
                continue;
            };
            let flight_key = InFlightKey::for_branch(
                &target.remote.host,
                &target.remote.owner,
                &target.remote.repo,
                identity,
                &target.branch,
            );
            if state.dedup.is_covered(&flight_key, PrFieldSet::Summary) {
                state.branches[idx].in_flight = true;
                continue;
            }
            state.branches[idx].in_flight = true;
            state.dedup.mark_in_flight(flight_key, PrFieldSet::Summary);
            branches.push((target, identity));
        }
        (keys, branches)
    };
    spawn_batches(inner, keys, branches, PrFieldSet::Summary, max_batches);
}

/// Schedules on-demand `BodyPreview` fetches ONLY for keys that lack a body
/// preview and are not already fetched, in-flight, compact-cooled, or blocked.
pub(crate) fn ensure_body_previews(inner: &Arc<Inner>, keys: &[PrKey]) {
    if keys.is_empty() {
        return;
    }
    let mut unique: Vec<PrKey> = Vec::with_capacity(keys.len());
    let mut hosts: Vec<String> = Vec::new();
    for key in keys {
        if is_known_non_github_host(&key.host) {
            continue;
        }
        if !unique.contains(key) {
            if !hosts.contains(&key.host) {
                hosts.push(key.host.clone());
            }
            unique.push(key.clone());
        }
    }
    if unique.is_empty() {
        return;
    }
    let identities = sync_identities_for_hosts(inner, &hosts);
    let now = Instant::now();
    let now_ms = now_millis();
    let claimed = {
        let mut state = inner.prs.lock();
        let mut claimed = Vec::new();
        for key in unique {
            if let Some(status) = inner.forge.fresh_status(&key.host, now_ms)
                && !matches!(status, ForgeStatus::Ready | ForgeStatus::Unknown)
            {
                continue;
            }
            let repo_key = (key.host.clone(), key.owner.clone(), key.repo.clone());
            if state
                .compact_repos
                .get(&repo_key)
                .is_some_and(|until| *until > now)
            {
                continue;
            }
            let Some(&identity) = identities.get(&key.host) else {
                continue;
            };
            let flight_key = InFlightKey::for_number(&key, identity);
            let active = state.dedup.active_fields(&flight_key);
            let Some(entry) = state.entries.get_mut(&key) else {
                continue;
            };
            if entry.record.body_preview.is_some()
                || entry.body_fetched
                || entry.record.state == PullRequestState::NotFound
            {
                continue;
            }
            match active {
                Some(PrFieldSet::BodyPreview) => continue,
                Some(PrFieldSet::Summary) => {
                    entry.want_body_preview = true;
                    continue;
                }
                None if entry.in_flight => {
                    entry.want_body_preview = true;
                    continue;
                }
                None => {
                    entry.in_flight = true;
                    entry.want_body_preview = false;
                }
            }
            state
                .dedup
                .mark_in_flight(flight_key, PrFieldSet::BodyPreview);
            claimed.push((key, identity));
        }
        claimed
    };
    spawn_batches(
        inner,
        claimed,
        Vec::new(),
        PrFieldSet::BodyPreview,
        usize::MAX,
    );
}

fn claim(
    state: &mut crate::prs::PrState,
    keys: Vec<PrKey>,
    identities: &HashMap<String, u64>,
    due: impl Fn(Instant) -> bool,
) -> Vec<(PrKey, u64)> {
    let mut claimed = Vec::new();
    for key in keys {
        let Some(&identity) = identities.get(&key.host) else {
            continue;
        };
        let flight_key = InFlightKey::for_number(&key, identity);
        if state.dedup.is_covered(&flight_key, PrFieldSet::Summary) {
            continue;
        }
        if let Some(entry) = state.entries.get_mut(&key)
            && !entry.in_flight
            && due(entry.due)
        {
            entry.in_flight = true;
            state.dedup.mark_in_flight(flight_key, PrFieldSet::Summary);
            claimed.push((key, identity));
        }
    }
    claimed
}

fn spawn_batches(
    inner: &Arc<Inner>,
    keys: Vec<(PrKey, u64)>,
    branches: Vec<(BranchTarget, u64)>,
    fields: PrFieldSet,
    max_batches: usize,
) {
    if keys.is_empty() && branches.is_empty() {
        return;
    }
    let mut groups: BTreeMap<RepoIdentityGroup, Vec<u64>> = BTreeMap::new();
    for (key, identity) in keys {
        groups
            .entry((key.host, key.owner, key.repo, identity))
            .or_default()
            .push(key.number);
    }
    let mut requests = Vec::new();
    for ((host, owner, repo, account_identity), numbers) in groups {
        for numbers in numbers.chunks(graphql::MAX_ALIASES) {
            requests.push(graphql::BatchRequest {
                host: host.clone(),
                owner: owner.clone(),
                repo: repo.clone(),
                account_identity,
                numbers: numbers.to_vec(),
                branch: None,
                fields,
            });
        }
    }
    for (target, account_identity) in branches {
        let (host, owner, repo) = (target.remote.host, target.remote.owner, target.remote.repo);
        if fields == PrFieldSet::Summary
            && let Some(req) = requests.iter_mut().find(|r| {
                r.branch.is_none()
                    && r.host == host
                    && r.owner == owner
                    && r.repo == repo
                    && r.account_identity == account_identity
            })
        {
            req.branch = Some(target.branch);
        } else {
            requests.push(graphql::BatchRequest {
                host,
                owner,
                repo,
                account_identity,
                numbers: Vec::new(),
                branch: Some(target.branch),
                fields: PrFieldSet::Summary,
            });
        }
    }
    requests.sort_by_key(|req| req.branch.is_none());
    let (now_batch, deferred) = requests.split_at(requests.len().min(max_batches));
    for request in deferred {
        release_request(inner, request);
    }
    for request in now_batch.iter().cloned() {
        inner.runtime.spawn(execute(Arc::clone(inner), request));
    }
}

struct InFlightReleaseGuard {
    inner: Arc<Inner>,
    request: Option<graphql::BatchRequest>,
}

impl InFlightReleaseGuard {
    fn disarm(&mut self) {
        self.request = None;
    }
}

impl Drop for InFlightReleaseGuard {
    fn drop(&mut self) {
        if let Some(request) = self.request.take() {
            release_request(&self.inner, &request);
        }
    }
}

async fn execute(inner: Arc<Inner>, request: graphql::BatchRequest) {
    let mut guard = InFlightReleaseGuard {
        inner: Arc::clone(&inner),
        request: Some(request.clone()),
    };
    let now = now_millis();
    if is_known_non_github_host(&request.host) {
        guard.disarm();
        let error = ForgeError::NonGitHubRemote {
            host: request.host.clone(),
        };
        let follow = apply_batch_outcome(&inner, &request, Err(error), now);
        dispatch_follow_up(&inner, follow);
        return;
    }
    let Ok(_slot) = inner.prs.gh_slots.acquire().await else {
        return;
    };
    let gh = inner.gh();
    let live_identity = gh.account_identity_fingerprint(&request.host);
    if live_identity != request.account_identity {
        let _ = sync_identities_for_hosts(&inner, std::slice::from_ref(&request.host));
        return;
    }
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
            None => return,
        },
    };
    if let Err(error) = &result
        && let Some(status) = ForgeStatus::from_error(error, now)
    {
        inner.forge.set(&request.host, status);
    }
    guard.disarm();
    let follow = apply_batch_outcome(&inner, &request, result, now);
    dispatch_follow_up(&inner, follow);
}

fn dispatch_follow_up(inner: &Arc<Inner>, follow: crate::pr_apply::ApplyFollowUp) {
    if !follow.body_previews.is_empty() {
        ensure_body_previews(inner, &follow.body_previews);
    }
    if follow.retrigger_branch {
        refresh_due(inner, usize::MAX, false);
    }
}
