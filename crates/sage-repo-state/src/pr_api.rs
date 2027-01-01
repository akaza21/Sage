//! The public pull-request surface of [`RepoStateService`]: linking URLs
//! found in chats, reading records, asking for refreshes, and the TTL tick
//! that runs only while the window is focused.

use std::{
    collections::HashMap,
    sync::{Arc, Weak, atomic::Ordering},
    time::Instant,
};

use sage_core::time::now_millis;
use sage_workbench_store::{PullRequestRecord, SettingsStore};

use crate::{
    BranchPullRequestTotal, Inner, RepoStateEvent, RepoStateService,
    forge::{ForgeStatus, PrKey, parse_pr_url},
    pr_apply::restore,
    pr_branches,
    pr_dedup::BranchCacheKey,
    pr_refresh,
    prs::{
        BranchSlot, MAX_BATCHES_PER_TICK, MAX_LINKS_PER_CHAT, MAX_URLS_PER_LINK, TICK, placeholder,
    },
};

/// Serialized FIFO writer so back-to-back link calls commit to SQLite in exact
/// live order without interleaving. Holds no `Arc<Inner>`, so dropping the
/// service closes the channel and lets the task exit cleanly.
pub(crate) fn spawn_link_writer(
    runtime: &tokio::runtime::Handle,
    settings: SettingsStore,
    mut rx: tokio::sync::mpsc::Receiver<(String, Vec<PullRequestRecord>)>,
) {
    runtime.spawn(async move {
        while let Some((chat, records)) = rx.recv().await {
            let store = settings.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = store.sync_chat_pull_request_links(&chat, &records);
            })
            .await;
        }
    });
}

/// Loads persisted links off the caller's thread, scrubbing any host whose `gh`
/// account switched while Sage was closed, then starts the TTL tick.
pub(crate) fn load_persisted(inner: &Arc<Inner>) {
    let weak = Arc::downgrade(inner);
    inner.runtime.spawn(async move {
        let loaded = if let Some(inner) = weak.upgrade()
            && let Some(settings) = inner.settings.clone()
        {
            let gh = inner.gh();
            let inner_for_gate = Arc::clone(&inner);
            tokio::task::spawn_blocking(move || {
                let _gate = sage_core::sync::lock(&inner_for_gate.prs.persist_gate);
                let mut rows = settings.load_chat_pull_request_links().unwrap_or_default();
                let stored = settings.pull_request_host_identities().unwrap_or_default();
                let mut hosts: Vec<String> = rows
                    .iter()
                    .map(|(_, r)| r.host.trim().to_ascii_lowercase())
                    .filter(|h| !h.is_empty())
                    .collect();
                hosts.sort();
                hosts.dedup();
                let mut purged_hosts = std::collections::HashSet::new();
                let mut live_identities = HashMap::with_capacity(hosts.len());
                for host in hosts {
                    let live = gh.account_identity_fingerprint(&host);
                    live_identities.insert(host.clone(), live);
                    if stored.get(&host).is_some_and(|&prev| prev != live) {
                        let _ = settings.clear_pull_request_metadata_for_host(&host);
                        let _ = settings.set_pull_request_host_identity(&host, live);
                        purged_hosts.insert(host);
                    }
                }
                if !purged_hosts.is_empty() {
                    for (_, record) in &mut rows {
                        let host = record.host.trim().to_ascii_lowercase();
                        if purged_hosts.contains(&host)
                            && let Some(key) =
                                PrKey::from_parts(&record.host, &record.repo, record.number)
                        {
                            *record = placeholder(&key);
                        }
                    }
                }
                (rows, live_identities)
            })
            .await
            .ok()
        } else {
            None
        };
        if let Some((rows, live_identities)) = loaded
            && let Some(inner) = weak.upgrade()
        {
            restore(&inner, rows, &live_identities);
        }
        tick(weak).await;
    });
}

async fn tick(weak: Weak<Inner>) {
    loop {
        tokio::time::sleep(TICK).await;
        let Some(inner) = weak.upgrade() else {
            return;
        };
        if inner.prs.focused.load(Ordering::Acquire) {
            pr_refresh::refresh_due(&inner, MAX_BATCHES_PER_TICK, false);
        }
    }
}

impl RepoStateService {
    /// Links GitHub pull-request URLs found in a chat, supplied newest-first
    /// (`urls[0]` is most recent). New PRs from recent turns land at the front
    /// in scan order (even when that turn re-mentions an older PR first), while
    /// `>8` rescan continuations append behind the already-linked prefix; known
    /// ones refresh only when due. Returns whether the chat gained a link.
    pub fn link_chat_pull_requests(&self, chat_id: &str, urls: &[String]) -> bool {
        let inner = self.inner();
        let mut keys: Vec<PrKey> = Vec::new();
        for url in urls {
            if let Some(key) = parse_pr_url(url)
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
        let mut added = 0_usize;
        {
            let mut state = inner.prs.lock();
            state.ensure_chat_slot(chat_id);
            let mut front_pos = 0_usize;
            let mut tail_pos: Option<usize> = None;
            for (i, key) in keys.iter().enumerate() {
                if state
                    .links
                    .get(chat_id)
                    .is_some_and(|links| links.contains(key))
                {
                    state.touch_chat_key(chat_id, key);
                    continue;
                }
                if added >= MAX_URLS_PER_LINK {
                    break;
                }
                if state
                    .links
                    .get(chat_id)
                    .is_some_and(|links| links.len() >= MAX_LINKS_PER_CHAT)
                {
                    continue;
                }
                if !state.admit(key.clone(), placeholder(key), Instant::now(), true) {
                    continue;
                }
                let insert_at = {
                    let existing = state.links.get(chat_id);
                    let has_following_existing = existing
                        .is_some_and(|links| keys[i + 1..].iter().any(|next| links.contains(next)));
                    let prev_existing_max = if i >= MAX_URLS_PER_LINK && !has_following_existing {
                        existing.and_then(|links| {
                            keys[..i]
                                .iter()
                                .filter_map(|prev| links.iter().position(|k| k == prev))
                                .max()
                        })
                    } else {
                        None
                    };
                    if let Some(prev_idx) = prev_existing_max {
                        let pos = tail_pos.map_or(prev_idx + 1, |p| p.max(prev_idx + 1));
                        tail_pos = Some(pos + 1);
                        pos
                    } else {
                        let pos = front_pos;
                        front_pos += 1;
                        pos
                    }
                };
                let _ = state.add_link_at(chat_id, insert_at, key.clone());
                added += 1;
            }
            if added > 0
                && let Some(writer) = &inner.link_writer
                && let Some(records) = state
                    .links
                    .get(chat_id)
                    .filter(|links| !links.is_empty())
                    .map(|links| links.iter().map(placeholder).collect::<Vec<_>>())
            {
                let _ = writer.try_send((chat_id.to_owned(), records));
            }
        }
        if added > 0 {
            inner.emit(RepoStateEvent::PullRequestsChanged);
        }
        pr_refresh::refresh_chat(inner, chat_id, false);
        added > 0
    }

    /// The pull requests `chat_id` links, as last fetched.
    pub fn chat_pull_requests(&self, chat_id: &str) -> Vec<PullRequestRecord> {
        let state = self.inner().prs.lock();
        state
            .links
            .get(chat_id)
            .map(|keys| state.records(keys))
            .unwrap_or_default()
    }

    /// Every linked chat's pull requests (bounded by the link caps).
    pub fn linked_pull_requests(&self) -> HashMap<String, Vec<PullRequestRecord>> {
        let state = self.inner().prs.lock();
        state
            .links
            .iter()
            .map(|(chat, keys)| (chat.clone(), state.records(keys)))
            .filter(|(_, records)| !records.is_empty())
            .collect()
    }

    /// Re-fetches every pull request `chat_id` links (its turn just ended).
    pub fn refresh_chat_pull_requests(&self, chat_id: &str) {
        pr_refresh::refresh_chat(self.inner(), chat_id, true);
    }

    /// Fetches linked pull requests whose TTL or backoff has passed.
    pub fn refresh_due_pull_requests(&self) {
        pr_refresh::refresh_due(self.inner(), MAX_BATCHES_PER_TICK, false);
    }

    /// Re-asks for the current branch's pull requests at once (after a push), plus due links.
    pub fn refresh_branch_pull_requests(&self) {
        self.inner().forge.expire_unready(now_millis());
        {
            let mut guard = self.inner().prs.lock();
            let state = &mut *guard;
            let mut keys_to_invalidate = Vec::new();
            for slot in &mut state.branches {
                slot.due = None;
                if let Some(id) = state.dedup.current_identity(&slot.target.remote.host) {
                    keys_to_invalidate.push(BranchCacheKey::new(
                        &slot.target.remote.host,
                        &slot.target.remote.owner,
                        &slot.target.remote.repo,
                        id,
                        &slot.target.branch,
                    ));
                }
            }
            for key in keys_to_invalidate {
                state.dedup.invalidate_branch(&key);
            }
        }
        pr_refresh::refresh_due(self.inner(), usize::MAX, false);
    }

    /// Re-fetches every linked pull request and the branch query (Refresh button).
    pub fn refresh_all_pull_requests(&self) {
        self.inner().forge.expire_unready(now_millis());
        self.inner().prs.lock().dedup.clear_branches();
        pr_refresh::refresh_due(self.inner(), usize::MAX, true);
    }

    /// Fetches `bodyText` previews on explicit detail demand (Surface Peek) ONLY
    /// for keys that lack a body preview and are not already fetched/in-flight/blocked.
    pub fn ensure_pull_request_body_previews(&self, keys: &[PrKey]) {
        pr_refresh::ensure_body_previews(self.inner(), keys);
    }

    /// Convenience wrapper over [`Self::ensure_pull_request_body_previews`] for PR URLs.
    pub fn ensure_pull_request_body_previews_for_urls(&self, urls: &[String]) {
        let keys: Vec<PrKey> = urls.iter().filter_map(|u| parse_pr_url(u)).collect();
        self.ensure_pull_request_body_previews(&keys);
    }

    /// The tick fetches due pull requests only while the window is focused.
    pub fn set_window_focused(&self, focused: bool) {
        self.inner().prs.focused.store(focused, Ordering::Release);
    }

    /// Pull requests whose head is the current branch of `project_id`, while subscribed.
    pub fn branch_pull_requests(&self, project_id: &str) -> Vec<PullRequestRecord> {
        let state = self.inner().prs.lock();
        let mut keys = Vec::new();
        for slot in state
            .branches
            .iter()
            .filter(|s| s.target.project_id == project_id)
        {
            for key in &slot.keys {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
        state.records(&keys)
    }

    /// Maps each top-level root's discovered branch PR URL to its owning `root_id`.
    /// Child-repository PRs are omitted because Editor's Pull Request rail only
    /// compares registered top-level workspace roots.
    pub fn branch_pull_request_roots(&self, project_id: &str) -> HashMap<String, String> {
        let state = self.inner().prs.lock();
        let mut out = HashMap::new();
        for slot in &state.branches {
            if slot.target.project_id != project_id || slot.target.is_child_repo {
                continue;
            }
            for key in &slot.keys {
                if let Some(entry) = state.entries.get(key) {
                    out.entry(entry.record.url.clone())
                        .or_insert_with(|| slot.target.root_id.clone());
                }
            }
        }
        out
    }

    pub fn branch_pull_request_totals(&self, project_id: &str) -> Vec<BranchPullRequestTotal> {
        let state = self.inner().prs.lock();
        let slots = state.branches.iter();
        slots
            .filter(|slot| slot.target.project_id == project_id)
            .map(|BranchSlot { target, total, .. }| BranchPullRequestTotal {
                host: target.remote.host.clone(),
                repo: format!("{}/{}", target.remote.owner, target.remote.repo),
                branch: target.branch.clone(),
                total: *total,
            })
            .collect()
    }

    pub fn is_finding_branch_pull_requests(&self, project_id: &str) -> bool {
        let state = self.inner().prs.lock();
        state
            .branches
            .iter()
            .any(|s| s.target.project_id == project_id && s.due.is_none())
    }

    /// Why the last question for the branch's pull requests got no answer.
    pub fn branch_pull_requests_error(&self, project_id: &str) -> Option<String> {
        let state = self.inner().prs.lock();
        state
            .branches
            .iter()
            .filter(|s| s.target.project_id == project_id)
            .find_map(|s| s.error.clone())
    }

    /// The forge host behind `project_id`'s current branch and what Sage knows of it.
    pub fn branch_forge(&self, project_id: &str) -> Option<(String, ForgeStatus)> {
        let host = {
            let state = self.inner().prs.lock();
            let mut matching = state
                .branches
                .iter()
                .filter(|s| s.target.project_id == project_id);
            let first = matching.next()?;
            matching
                .find(|s| !crate::forge::is_known_non_github_host(&s.target.remote.host))
                .unwrap_or(first)
                .target
                .remote
                .host
                .clone()
        };
        let status = self.forge_status(&host);
        Some((host, status))
    }

    pub fn forge_status(&self, host: &str) -> ForgeStatus {
        self.inner().forge.status(host)
    }

    /// The project currently subscribed for branch pull requests, if any.
    pub fn subscribed_branch_project(&self) -> Option<String> {
        self.inner().prs.lock().branch_desired_project.clone()
    }

    /// Shows `project_id`'s current-branch pull requests while subscribed
    /// (`None` unsubscribes). The query rides the next batched window.
    pub fn subscribe_branch_pull_requests(&self, project_id: Option<&str>) {
        let snapshot = project_id.and_then(|id| self.snapshot(id));
        pr_branches::subscribe_branch(Arc::clone(self.inner()), project_id, snapshot);
    }
}
