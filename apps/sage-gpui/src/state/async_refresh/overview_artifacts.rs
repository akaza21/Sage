//! Zero-body Overview artifact summary state, `SharedArtifactCatalog` cache (`#1386`-`#1388`),
//! and state owner memory accounting (`#1385`).

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::Context;
use sage_host_protocol::id::HostId;
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use crate::agent::artifact_surface::{
    ArtifactCatalogKey, ChatArtifact, SharedArtifactCatalog, show_unsaved,
};
use crate::state::WorkbenchState;

const OVERVIEW_ARTIFACT_TOP_LIMIT: usize = 6;
pub(crate) const MAX_DIRTY_ARTIFACT_IDS: usize = 256;

/// Zero-body DB artifact summaries loaded for a single `(host, project, chat, revision)` (`#1386`).
#[derive(Clone)]
pub(crate) struct DbArtifactsEntry {
    pub host_id: HostId,
    pub project_id: String,
    pub chat_id: String,
    pub revision: u64,
    pub items: Arc<[Arc<ChatArtifact>]>,
}

/// Metadata-only Overview artifact summary entry scoped by `HostId` (zero body reads, `#1386`).
#[derive(Debug, Clone)]
pub(crate) struct OverviewArtifactOverviewEntry {
    pub host_id: HostId,
    pub project_id: String,
    pub chat_id: String,
    pub rev: u64,
    pub overview: sage_db::artifacts::ChatArtifactOverview,
}

/// Single state-owned active-chat artifact store & loader (`#1386`-`#1388`), shared by Overview
/// and the right-pane Artifacts lens with zero duplicate loaders or body reads.
#[derive(Default)]
pub(crate) struct OverviewArtifactsState {
    pub unsaved: crate::state::unsaved_artifacts::UnsavedArtifacts,
    pub overview: Option<OverviewArtifactOverviewEntry>,
    pub overview_requested: Option<(HostId, String, String, u64)>,
    pub overview_task: Option<gpui::Task<()>>,
    pub db: Option<DbArtifactsEntry>,
    pub dirty_artifact_ids: Vec<(HostId, String, String, Option<String>)>,
    pub older: Option<(HostId, String, String, Vec<Arc<ChatArtifact>>)>,
    pub older_revision: u64,
    pub older_head_cursor: Option<sage_acp_protocol::intent::PageCursor>,
    pub next_older_cursor: Option<sage_acp_protocol::intent::PageCursor>,
    pub older_loaded_chat: Option<(HostId, String, String)>,
    pub older_requested_key: Option<(
        HostId,
        String,
        String,
        Option<sage_acp_protocol::intent::PageCursor>,
    )>,
    pub older_cancel: Option<Arc<AtomicBool>>,
    pub loading_older: bool,
    pub requested: Option<(HostId, String, String, u64)>,
    pub task: Option<gpui::Task<()>>,
    pub older_task: Option<gpui::Task<()>>,
    pub catalog_cache: RefCell<Option<SharedArtifactCatalog>>,
}

impl OverviewArtifactsState {
    pub(crate) fn clear(&mut self) {
        if let Some(flag) = self.older_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        *self = Self::default();
    }

    pub(crate) fn cancel_older_scan(&mut self) {
        if let Some(flag) = self.older_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.older_task = None;
        self.older_requested_key = None;
        self.loading_older = false;
    }

    pub(crate) fn note_dirty_artifact(
        &mut self,
        host_id: HostId,
        project_id: String,
        chat_id: String,
        artifact_id: Option<String>,
    ) {
        if self.dirty_artifact_ids.len() >= MAX_DIRTY_ARTIFACT_IDS {
            self.dirty_artifact_ids.remove(0);
        }
        let entry = (host_id, project_id, chat_id, artifact_id);
        if !self.dirty_artifact_ids.contains(&entry) {
            self.dirty_artifact_ids.push(entry);
        }
    }
}

/// RAII guard for opt-in `#1383` action tracing across async chat switches.
pub(in crate::state) struct PendingPerfAction(Option<sage_core::perf_trace::ActionId>);

impl PendingPerfAction {
    pub(in crate::state) fn begin_chat_switch(host_id: HostId) -> Self {
        if !sage_core::perf_trace::is_enabled() {
            return Self(None);
        }
        let locality = if host_id.is_local() {
            sage_core::perf_trace::HostLocality::Local
        } else {
            sage_core::perf_trace::HostLocality::Remote
        };
        Self(sage_core::perf_trace::begin_action(
            sage_core::perf_trace::ActionKind::ChatSwitch,
            locality,
        ))
    }

    pub(in crate::state) fn action_id(&self) -> Option<sage_core::perf_trace::ActionId> {
        self.0
    }

    pub(in crate::state) fn finish(&mut self, outcome: sage_core::perf_trace::ActionOutcome) {
        if let Some(id) = self.0.take() {
            sage_core::perf_trace::complete_action(Some(id), outcome);
        }
    }

    pub(in crate::state) fn take(&mut self) -> Option<sage_core::perf_trace::ActionId> {
        self.0.take()
    }
}

impl Drop for PendingPerfAction {
    fn drop(&mut self) {
        self.finish(sage_core::perf_trace::ActionOutcome::Cancelled);
    }
}

impl WorkbenchState {
    pub(crate) fn take_pending_perf_frame_actions(
        &mut self,
    ) -> Vec<sage_core::perf_trace::ActionId> {
        if self.async_refresh.pending_perf_frame_actions.is_empty() {
            Vec::new()
        } else {
            std::mem::take(&mut self.async_refresh.pending_perf_frame_actions)
        }
    }

    pub fn sync_overview_artifact_summary_async(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, chat_id)) = self
            .active_project
            .as_ref()
            .map(|p| p.id.clone())
            .zip(self.active_chat_id.clone())
        else {
            self.overview_artifacts.overview = None;
            self.overview_artifacts.overview_requested = None;
            self.overview_artifacts.overview_task = None;
            return;
        };
        let host = self.active_host_id();
        let key = (
            host,
            project_id.clone(),
            chat_id.clone(),
            self.artifacts_revision,
        );
        let fresh = self.overview_artifacts.overview.as_ref().is_some_and(|e| {
            e.host_id == key.0 && e.project_id == key.1 && e.chat_id == key.2 && e.rev == key.3
        });
        if fresh || self.overview_artifacts.overview_requested.as_ref() == Some(&key) {
            return;
        }
        if self
            .overview_artifacts
            .overview
            .as_ref()
            .is_some_and(|e| e.host_id != key.0 || e.project_id != key.1 || e.chat_id != key.2)
        {
            self.overview_artifacts.overview = None;
        }
        self.overview_artifacts.overview_requested = Some(key.clone());
        let (runtime, pid_bg, cid_bg) = (self.runtime.clone(), project_id, chat_id);
        self.overview_artifacts.overview_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .chat_artifact_overview_for_host(
                            host,
                            &pid_bg,
                            &cid_bg,
                            OVERVIEW_ARTIFACT_TOP_LIMIT,
                        )
                        .ok()
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.overview_artifacts.overview_task = None;
                if s.overview_artifacts.overview_requested.as_ref() == Some(&key) {
                    s.overview_artifacts.overview_requested = None;
                }
                let same = s.active_host_id() == key.0
                    && s.active_project.as_ref().is_some_and(|p| p.id == key.1)
                    && s.active_chat_id.as_deref() == Some(key.2.as_str());
                if same && let Some(overview) = loaded {
                    s.overview_artifacts.overview = Some(OverviewArtifactOverviewEntry {
                        host_id: key.0,
                        project_id: key.1.clone(),
                        chat_id: key.2.clone(),
                        rev: key.3,
                        overview,
                    });
                    cx.notify();
                }
            });
        }));
    }

    /// Cached, `Arc`-shared merged artifact catalog for the active chat (`#1388`).
    pub fn active_chat_artifact_catalog_shared(&self) -> Arc<[Arc<ChatArtifact>]> {
        self.active_chat_artifact_catalog_keeping_shared(|_| false)
    }

    pub(crate) fn active_chat_artifact_catalog_keeping_shared(
        &self,
        keeps_saved: impl Fn(&str) -> bool,
    ) -> Arc<[Arc<ChatArtifact>]> {
        let Some(cid) = self.active_chat_id.as_deref() else {
            return Arc::from([]);
        };
        let host_id = self.active_host_id();
        let pid = self.active_project.as_ref().map(|p| p.id.as_str());
        let loaded = self.chat_pages.get(cid);
        let db = self
            .overview_artifacts
            .db
            .as_ref()
            .filter(|e| {
                e.host_id == host_id && pid == Some(e.project_id.as_str()) && e.chat_id == cid
            })
            .map_or(&[][..], |e| e.items.as_ref());
        let older = self
            .overview_artifacts
            .older
            .as_ref()
            .filter(|(h, p, c, _)| *h == host_id && pid == Some(p.as_str()) && c == cid)
            .map_or(&[][..], |(_, _, _, items)| items.as_slice());
        let repo_changes = self.flattened_repo_changes();
        let unsaved = self.unsaved_artifacts();
        let key = ArtifactCatalogKey {
            host_id,
            project_id: pid.map(str::to_owned),
            chat_id: Some(cid.to_owned()),
            artifacts_revision: self.artifacts_revision,
            git_revision: self.git_revision,
            older_revision: self.overview_artifacts.older_revision,
            unsaved_revision: unsaved_signature(unsaved),
            repo_changes_sig: repo_changes_signature(&repo_changes),
            db_items_ptr: db.as_ptr() as usize,
            db_items_len: db.len(),
            page_turns_len: loaded.map_or(0, |l| l.page.turns.as_slice().len()),
            page_projection_revision: loaded.map_or(0, |l| l.page.projection_revision.get()),
        };
        let base = SharedArtifactCatalog::get_or_build(
            &self.overview_artifacts.catalog_cache,
            key,
            db,
            loaded,
            &repo_changes,
            older,
        );
        if unsaved.is_empty() {
            return base;
        }
        let mut owned: Vec<ChatArtifact> = base.iter().map(|a| (**a).clone()).collect();
        show_unsaved(&mut owned, unsaved, keeps_saved);
        owned.into_iter().map(Arc::new).collect()
    }

    pub fn active_chat_artifact_overview(
        &self,
    ) -> Option<&sage_db::artifacts::ChatArtifactOverview> {
        let host = self.active_host_id();
        let pid = self.active_project.as_ref().map(|p| p.id.as_str())?;
        let cid = self.active_chat_id.as_deref()?;
        self.overview_artifacts
            .overview
            .as_ref()
            .filter(|e| e.host_id == host && e.project_id == pid && e.chat_id == cid)
            .map(|e| &e.overview)
    }

    pub fn active_chat_artifact_catalog(&self) -> Vec<ChatArtifact> {
        self.active_chat_artifact_catalog_shared()
            .iter()
            .map(|a| (**a).clone())
            .collect()
    }

    /// Structured per-owner live byte and count accounting for `#1385` churn/soak detection.
    pub fn host_owner_memory_stats(&self) -> Vec<OwnerMemoryStat> {
        let chat_page_bytes: u64 = self
            .chat_pages
            .values()
            .map(|loaded| {
                let turns = loaded.page.turns.as_slice().len() as u64;
                let measured: u64 = loaded
                    .sizes
                    .turn_bytes
                    .iter()
                    .copied()
                    .map(|b| b as u64)
                    .fold(0u64, u64::saturating_add);
                measured.max(turns.saturating_mul(2048))
            })
            .fold(0u64, u64::saturating_add);
        let ws_count = self.hosts.workspaces.iter().count();
        let ws_chat_pages: usize = self
            .hosts
            .workspaces
            .iter()
            .map(|(_, ws)| ws.chat_pages.len())
            .sum();
        let lease_count = self.remote_browser_leases.len();
        let resync_count = self.async_refresh.resyncs.len();

        vec![
            OwnerMemoryStat {
                owner_key: "state.chat_pages".to_owned(),
                class: OwnerRetentionClass::IntentionalWarmCache,
                live_bytes: chat_page_bytes,
                live_count: self.chat_pages.len() + ws_chat_pages,
                cap_bytes: None,
                cap_count: Some(2 * (ws_count + 1)),
                active_jobs: self.async_refresh.remote_page_reads.len(),
                active_subscriptions: 0,
            },
            OwnerMemoryStat {
                owner_key: "state.host_workspaces".to_owned(),
                class: OwnerRetentionClass::IntentionalWarmCache,
                live_bytes: (ws_count as u64).saturating_mul(4096),
                live_count: ws_count,
                cap_bytes: None,
                cap_count: None,
                active_jobs: resync_count,
                active_subscriptions: 0,
            },
            OwnerMemoryStat {
                owner_key: "state.remote_browser_leases".to_owned(),
                class: OwnerRetentionClass::ActiveCommand,
                live_bytes: (lease_count as u64).saturating_mul(256),
                live_count: lease_count,
                cap_bytes: None,
                cap_count: None,
                active_jobs: lease_count,
                active_subscriptions: lease_count,
            },
        ]
    }
}

fn unsaved_signature(unsaved: &[sage_acp_core::UnsavedArtifact]) -> u64 {
    let mut h = DefaultHasher::new();
    unsaved.len().hash(&mut h);
    for item in unsaved {
        item.tool_call_id.hash(&mut h);
        item.artifact_id.hash(&mut h);
        item.title.hash(&mut h);
        item.content.len().hash(&mut h);
        item.open.hash(&mut h);
        item.is_patch.hash(&mut h);
    }
    h.finish()
}

fn repo_changes_signature(changes: &[sage_domain::repository::FileChange]) -> u64 {
    let mut h = DefaultHasher::new();
    changes.len().hash(&mut h);
    for ch in changes {
        ch.resource.hash(&mut h);
        ch.additions.hash(&mut h);
        ch.deletions.hash(&mut h);
    }
    h.finish()
}
