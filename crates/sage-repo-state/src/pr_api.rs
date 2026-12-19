//! The public pull-request surface of [`RepoStateService`]: linking URLs
//! found in chats, reading records, asking for refreshes, and the TTL tick
//! that runs only while the window is focused.

use std::{
    collections::HashMap,
    sync::{Arc, Weak, atomic::Ordering},
    time::Instant,
};

use sage_workbench_store::PullRequestRecord;

use crate::{
    Inner, RepoStateEvent, RepoStateService,
    forge::{ForgeStatus, PrKey, parse_pr_url, parse_remote_url},
    pr_refresh,
    prs::{
        BranchTarget, MAX_BATCHES_PER_TICK, MAX_LINKS_PER_CHAT, MAX_URLS_PER_LINK, TICK,
        placeholder, restore,
    },
    remote_url,
};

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
    /// Links GitHub pull-request URLs found in a chat. New ones are fetched at
    /// once; known ones only when due. Returns whether the chat gained a link.
    pub fn link_chat_pull_requests(&self, chat_id: &str, urls: &[String]) -> bool {
        let inner = self.inner();
        let keys: Vec<PrKey> = urls.iter().filter_map(|url| parse_pr_url(url)).collect();
        let mut added = Vec::new();
        let mut touched = Vec::new();
        {
            let mut state = inner.prs.lock();
            state.ensure_chat_slot(chat_id);
            for key in keys {
                if added.len() >= MAX_URLS_PER_LINK {
                    break;
                }
                if state
                    .links
                    .get(chat_id)
                    .is_some_and(|links| links.contains(&key))
                {
                    state.touch_chat_key(chat_id, &key);
                    if touched.len() < MAX_URLS_PER_LINK {
                        touched.push(key);
                    }
                    continue;
                }
                if state
                    .links
                    .get(chat_id)
                    .is_some_and(|links| links.len() >= MAX_LINKS_PER_CHAT)
                {
                    continue;
                }
                if !state.admit(key.clone(), placeholder(&key), Instant::now(), true) {
                    continue;
                }
                state.add_link(chat_id, key.clone());
                added.push(key);
            }
        }
        if let Some(settings) = inner.settings.clone()
            && (!added.is_empty() || !touched.is_empty())
        {
            let chat = chat_id.to_owned();
            let records: Vec<PullRequestRecord> =
                touched.iter().chain(&added).map(placeholder).collect();
            inner.runtime.spawn_blocking(move || {
                for record in records {
                    let _ = settings.link_chat_pull_request(&chat, &record);
                }
            });
        }
        if !added.is_empty() {
            inner.emit(RepoStateEvent::PullRequestsChanged);
        }
        pr_refresh::refresh_chat(inner, chat_id, false);
        !added.is_empty()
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
        pr_refresh::refresh_due(self.inner(), usize::MAX, false);
    }

    /// Re-asks for the current branch's pull requests at once (after a push), plus due links.
    pub fn refresh_branch_pull_requests(&self) {
        self.inner().prs.lock().branch_due = None;
        pr_refresh::refresh_due(self.inner(), usize::MAX, false);
    }

    /// Re-fetches every linked pull request and the branch query (Refresh button).
    pub fn refresh_all_pull_requests(&self) {
        pr_refresh::refresh_due(self.inner(), usize::MAX, true);
    }

    /// The tick fetches due pull requests only while the window is focused.
    pub fn set_window_focused(&self, focused: bool) {
        self.inner().prs.focused.store(focused, Ordering::Release);
    }

    /// Pull requests whose head is the current branch of `project_id`, while subscribed.
    pub fn branch_pull_requests(&self, project_id: &str) -> Vec<PullRequestRecord> {
        let state = self.inner().prs.lock();
        match &state.branch {
            Some(target) if target.project_id == project_id => state.records(&state.branch_keys),
            _ => Vec::new(),
        }
    }

    /// The forge host behind `project_id`'s current branch and what Sage knows of it.
    pub fn branch_forge(&self, project_id: &str) -> Option<(String, ForgeStatus)> {
        let host = {
            let state = self.inner().prs.lock();
            let target = state.branch.as_ref()?;
            (target.project_id == project_id).then(|| target.remote.host.clone())?
        };
        let status = self.forge_status(&host);
        Some((host, status))
    }

    pub fn forge_status(&self, host: &str) -> ForgeStatus {
        self.inner().forge.status(host)
    }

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
            pr_refresh::refresh_due(&inner, usize::MAX, false);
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
