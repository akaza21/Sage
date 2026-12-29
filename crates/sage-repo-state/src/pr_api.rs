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
    forge::{ForgeStatus, PrKey, parse_pr_url, parse_remote_url},
    pr_refresh,
    prs::{
        BranchSlot, BranchTarget, MAX_BATCHES_PER_TICK, MAX_BRANCH_TARGETS, MAX_LINKS_PER_CHAT,
        MAX_URLS_PER_LINK, TICK, placeholder, restore,
    },
    remote_url,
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

/// Loads persisted links off the caller's thread, then starts the TTL tick.
pub(crate) fn load_persisted(inner: &Arc<Inner>) {
    let weak = Arc::downgrade(inner);
    inner.runtime.spawn(async move {
        let settings = weak.upgrade().and_then(|inner| inner.settings.clone());
        if let Some(settings) = settings {
            let rows = tokio::task::spawn_blocking(move || settings.load_chat_pull_request_links())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            if let Some(inner) = weak.upgrade() {
                restore(&inner, rows);
            }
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
        for slot in &mut self.inner().prs.lock().branches {
            slot.due = None;
        }
        pr_refresh::refresh_due(self.inner(), usize::MAX, false);
    }

    /// Re-fetches every linked pull request and the branch query (Refresh button).
    pub fn refresh_all_pull_requests(&self) {
        self.inner().forge.expire_unready(now_millis());
        pr_refresh::refresh_due(self.inner(), usize::MAX, true);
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
        let inner = Arc::clone(self.inner());
        let (generation, was_subscribed) = {
            let mut state = inner.prs.lock();
            state.branch_sub_gen = state.branch_sub_gen.wrapping_add(1);
            state.branch_desired_project = project_id.map(str::to_owned);
            let was_subscribed = !state.branches.is_empty();
            if project_id.is_none() {
                state.branches.clear();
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
            let targets = snapshot
                .map(|snap| branch_targets(&inner, &snap))
                .unwrap_or_default();
            let has_targets = !targets.is_empty();
            let (changed, needs_refresh) = {
                let mut state = inner.prs.lock();
                if state.branch_sub_gen != generation {
                    return;
                }
                let changed = !state.branches.iter().map(|s| &s.target).eq(targets.iter());
                let mut added_new = false;
                if changed {
                    let mut old = std::mem::take(&mut state.branches);
                    state.branches = targets
                        .into_iter()
                        .map(|target| {
                            if let Some(i) = old.iter().position(|s| s.target == target) {
                                old.swap_remove(i)
                            } else {
                                added_new = true;
                                BranchSlot::new(target)
                            }
                        })
                        .collect();
                }
                (changed, added_new && has_targets)
            };
            if changed {
                inner.emit(RepoStateEvent::PullRequestsChanged);
                if needs_refresh {
                    pr_refresh::refresh_due(&inner, MAX_BATCHES_PER_TICK, false);
                }
            }
        });
    }
}

fn branch_targets(inner: &Inner, snapshot: &crate::ProjectRepoSnapshot) -> Vec<BranchTarget> {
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
