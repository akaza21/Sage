//! Applies finished GraphQL pull-request batch outcomes into [`crate::prs::PrState`]
//! and persists linked records, enforcing account-identity isolation (#1434).

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use sage_workbench_store::{PullRequestRecord, PullRequestState};

use crate::{
    Inner, RepoStateEvent,
    forge::{
        ForgeError, PrKey,
        graphql::{self, PrFieldSet},
    },
    pr_dedup::{BranchCacheKey, InFlightKey, PrDedup},
    prs::{backoff, ttl},
};

pub(crate) struct ApplyFollowUp {
    pub(crate) body_previews: Vec<PrKey>,
    pub(crate) retrigger_branch: bool,
}

pub(crate) fn apply_batch_outcome(
    inner: &Arc<Inner>,
    request: &graphql::BatchRequest,
    result: Result<graphql::BatchOutcome, ForgeError>,
    now_ms: i64,
) -> ApplyFollowUp {
    let now = Instant::now();
    let mut successes = Vec::new();
    let mut failures = Vec::new();
    let mut follow_up_bodies = Vec::new();
    let retrigger_branch;
    {
        let mut state = inner.prs.lock();
        clear_dedup_keys(&mut state.dedup, request);
        if state.dedup.current_identity(&request.host) != Some(request.account_identity) {
            return ApplyFollowUp {
                body_previews: Vec::new(),
                retrigger_branch: false,
            };
        }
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
                let preserve_preview =
                    request.fields == PrFieldSet::Summary || outcome.compact_fallback;
                for (number, fetch) in outcome.prs {
                    let key = key_of(request, number);
                    let Some(entry) = state.entries.get_mut(&key) else {
                        continue;
                    };
                    match fetch {
                        graphql::PrFetch::Found(record) => {
                            let mut next = *record;
                            if request.fields == PrFieldSet::BodyPreview {
                                entry.body_fetched = true;
                                entry.want_body_preview = false;
                            } else if next.updated_at_ms != entry.record.updated_at_ms {
                                entry.body_fetched = false;
                            }
                            if preserve_preview && next.body_preview.is_none() {
                                next.body_preview = entry.record.body_preview.clone();
                            }
                            entry.record = next;
                            entry.failures = 0;
                            entry.in_flight = false;
                            entry.due = now + ttl(entry.record.state);
                            if entry.want_body_preview
                                && entry.record.body_preview.is_none()
                                && !entry.body_fetched
                            {
                                follow_up_bodies.push(key.clone());
                            }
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
                            entry.want_body_preview = false;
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
                                    if record.updated_at_ms != entry.record.updated_at_ms {
                                        entry.body_fetched = false;
                                    }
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
                            let due = now + Duration::from_secs(120);
                            if let Some(branch) = request.branch.as_deref() {
                                state.dedup.save_branch(
                                    BranchCacheKey::new(
                                        &request.host,
                                        &request.owner,
                                        &request.repo,
                                        request.account_identity,
                                        branch,
                                    ),
                                    admitted.clone(),
                                    total,
                                    due,
                                    None,
                                );
                            }
                            let slot = &mut state.branches[idx];
                            slot.keys = admitted;
                            slot.total = total;
                            slot.error = None;
                            slot.due = Some(due);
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
                let terminal = matches!(
                    error,
                    ForgeError::NotFound | ForgeError::NonGitHubRemote { .. }
                );
                for number in &request.numbers {
                    let key = key_of(request, *number);
                    let Some(entry) = state.entries.get_mut(&key) else {
                        continue;
                    };
                    entry.failures += 1;
                    entry.in_flight = false;
                    if terminal {
                        entry.want_body_preview = false;
                    }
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
    persist(
        inner,
        (request.host.clone(), request.account_identity),
        successes,
        failures,
    );
    inner.emit(RepoStateEvent::PullRequestsChanged);
    ApplyFollowUp {
        body_previews: follow_up_bodies,
        retrigger_branch,
    }
}

pub(crate) fn clear_dedup_keys(dedup: &mut PrDedup, request: &graphql::BatchRequest) {
    for number in &request.numbers {
        dedup.clear_in_flight(&InFlightKey::for_number(
            &key_of(request, *number),
            request.account_identity,
        ));
    }
    if let Some(branch) = request.branch.as_deref() {
        dedup.clear_in_flight(&InFlightKey::for_branch(
            &request.host,
            &request.owner,
            &request.repo,
            request.account_identity,
            branch,
        ));
    }
}

/// Unclaims entries a skipped or aborted request held.
pub(crate) fn release_request(inner: &Arc<Inner>, request: &graphql::BatchRequest) {
    let mut state = inner.prs.lock();
    clear_dedup_keys(&mut state.dedup, request);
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

pub(crate) fn key_of(request: &graphql::BatchRequest, number: u64) -> PrKey {
    PrKey {
        host: request.host.clone(),
        owner: request.owner.clone(),
        repo: request.repo.clone(),
        number,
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

fn persist(
    inner: &Arc<Inner>,
    host_identity: (String, u64),
    successes: Vec<(PrKey, PullRequestRecord)>,
    failures: Vec<(PrKey, PullRequestRecord)>,
) {
    let Some(settings) = inner.settings.clone() else {
        return;
    };
    if successes.is_empty() && failures.is_empty() {
        return;
    }
    let inner_ref = Arc::clone(inner);
    inner.runtime.spawn_blocking(move || {
        let (host, identity) = host_identity;
        let _gate = sage_core::sync::lock(&inner_ref.prs.persist_gate);
        if inner_ref.prs.lock().dedup.current_identity(&host) != Some(identity) {
            return;
        }
        let _ = settings.set_pull_request_host_identity(&host, identity);
        for (_, record) in successes {
            if inner_ref.prs.lock().dedup.current_identity(&host) != Some(identity) {
                return;
            }
            let _ = settings.upsert_pull_request(&record);
        }
        for (_, record) in failures {
            if inner_ref.prs.lock().dedup.current_identity(&host) != Some(identity) {
                return;
            }
            let error = record.last_error.clone().unwrap_or_default();
            let _ = settings.record_pull_request_error(&record, &error);
        }
    });
}

pub(crate) fn restore(
    inner: &Inner,
    rows: Vec<(String, PullRequestRecord)>,
    live_identities: &std::collections::HashMap<String, u64>,
) {
    let now = Instant::now();
    let mut state = inner.prs.lock();
    let mut pre_existing: Vec<(u64, String, PrKey)> = Vec::new();
    for (chat, keys) in &state.links {
        let chat_ts = state.chat_touched.get(chat).copied().unwrap_or(0);
        for key in keys {
            let entry_ts = state.entries.get(key).map_or(0, |e| e.last_touched);
            pre_existing.push((chat_ts.max(entry_ts), chat.clone(), key.clone()));
        }
    }
    pre_existing.sort_by_key(|(ts, _, _)| *ts);
    let mut admitted: Vec<(String, PrKey)> = Vec::new();
    for (chat_id, mut record) in rows {
        let Some(key) = PrKey::from_parts(&record.host, &record.repo, record.number) else {
            continue;
        };
        if let Some(&live_id) = live_identities.get(&key.host) {
            match state.dedup.current_identity(&key.host) {
                None => {
                    let _ = state.dedup.sync_host_identity(&key.host, live_id);
                }
                Some(active_id) if active_id != live_id => {
                    record = crate::prs::placeholder(&key);
                }
                Some(_) => {}
            }
        }
        if !state.links.contains_key(&chat_id) && state.links.len() >= crate::prs::MAX_LINKED_CHATS
        {
            continue;
        }
        if state.links.get(&chat_id).is_some_and(|links| {
            links.len() >= crate::prs::MAX_LINKS_PER_CHAT || links.contains(&key)
        }) {
            continue;
        }
        if state.entries.len() >= crate::prs::MAX_ENTRIES && !state.entries.contains_key(&key) {
            continue;
        }
        if !state.admit(key.clone(), record, now, false) {
            continue;
        }
        state.add_restored_link(&chat_id, key.clone());
        admitted.push((chat_id, key));
    }
    // `rows` arrive newest-first so the caps keep the most recent links; stamp
    // LRU recency oldest-to-newest, then re-touch any links created live before
    // restore finished so the chat open at launch stays newest.
    for (chat_id, key) in admitted.into_iter().rev() {
        state.touch_chat_key(&chat_id, &key);
    }
    for (_, chat_id, key) in pre_existing {
        state.touch_chat_key(&chat_id, &key);
    }
    drop(state);
    inner.emit(RepoStateEvent::PullRequestsChanged);
}
