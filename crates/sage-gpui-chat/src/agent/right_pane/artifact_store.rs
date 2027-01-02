use std::collections::{HashMap, HashSet, VecDeque};

use gpui::{AppContext as _, Context, Task};
use sage_core::artifacts::ArtifactAnnotation;
use sage_host_protocol::id::HostId;

use sage_gpui_core::state::WorkbenchState;

use super::AgentRightPane;
use super::artifact_model::ArtifactOrigin;
use super::artifact_writing::unsaved_id;
use super::artifacts::ChatArtifact;
use super::workspace_preview_cache::workspace_media_manifest_json;

pub(super) const MAX_HYDRATED_ARTIFACT_DETAILS: usize = 8;

#[derive(Clone)]
pub(super) struct HydratedArtifactDetail {
    pub content: String,
    pub version: u32,
    pub version_count: u32,
    pub summary: Option<String>,
    pub annotations: Vec<ArtifactAnnotation>,
    pub stale: bool,
}

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    synced_chat: Option<(HostId, String, String)>,
    synced_revision: Option<u64>,
    known_ids: HashSet<String>,
    pub(super) summary_unresolved_counts: HashMap<String, usize>,
    pub(super) details: HashMap<String, HydratedArtifactDetail>,
    detail_order: VecDeque<String>,
    detail_requested: Option<(HostId, String, String, String, u32)>,
    detail_task: Option<Task<()>>,
    pub(super) versions: HashMap<(String, u32), (String, Option<String>)>,
    pub(super) version_requested: Option<(String, u32)>,
    pub(super) version_task: Option<Task<()>>,
    pub(super) detail_reads: u64,
}

impl DbArtifactsCache {
    fn put_detail(&mut self, id: String, detail: HydratedArtifactDetail) {
        self.detail_order.retain(|existing| existing != &id);
        self.detail_order.push_back(id.clone());
        self.details.insert(id, detail);
        while self.details.len() > MAX_HYDRATED_ARTIFACT_DETAILS {
            if let Some(evicted) = self.detail_order.pop_front() {
                self.details.remove(&evicted);
            } else {
                break;
            }
        }
    }

    fn seed_stale(&mut self, id: String, content: String) {
        self.put_detail(
            id,
            HydratedArtifactDetail {
                content,
                version: 1,
                version_count: 1,
                summary: None,
                annotations: Vec::new(),
                stale: true,
            },
        );
    }

    pub(super) fn needs_rehydrate(&self, artifact_id: &str) -> bool {
        self.details.get(artifact_id).is_none_or(|d| d.stale)
    }

    fn invalidate_artifact(&mut self, artifact_id: &str, keep_stale: bool) {
        if keep_stale && let Some(d) = self.details.get_mut(artifact_id) {
            d.stale = true;
        } else {
            self.details.remove(artifact_id);
            self.detail_order.retain(|id| id != artifact_id);
        }
        self.versions.retain(|(id, _), _| id != artifact_id);
        if self
            .detail_requested
            .as_ref()
            .is_some_and(|(_, _, _, id, _)| id == artifact_id)
        {
            self.detail_requested = None;
            self.detail_task = None;
        }
    }

    fn invalidate_all(&mut self, selected_id: Option<&str>) {
        self.details.retain(|id, d| {
            let keep = selected_id == Some(id.as_str());
            if keep {
                d.stale = true;
            }
            keep
        });
        self.detail_order.retain(|id| self.details.contains_key(id));
        self.detail_requested = None;
        self.detail_task = None;
        self.versions.clear();
    }
}

impl AgentRightPane {
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.sync_overview_db_artifacts_async(cx));
        let host_id = self.state.read(cx).active_host_id();
        let chat = self
            .active_db_context(cx)
            .map(|(project, chat, _)| (host_id, project, chat));
        let chat_switched = self.db_artifacts.synced_chat != chat;
        if chat_switched {
            self.db_artifacts = DbArtifactsCache::default();
            self.db_artifacts.synced_chat = chat.clone();
        }
        let Some(chat) = chat else {
            return;
        };
        if chat_switched {
            self.selected_artifact_id = None;
            self.artifact_editor.selected_version = None;
            self.artifact_annotations.reset_for_chat_switch();
            self.artifact_explorer.reset();
            self.workspace_previews.clear();
        }
        let dirty_ids = self.state.update(cx, |s, _| {
            let mut matched = Vec::new();
            s.overview_artifacts.dirty_artifact_ids.retain(|e| {
                let hit = e.0 == chat.0 && e.1 == chat.1 && e.2 == chat.2;
                if hit {
                    matched.push(e.3.clone());
                }
                !hit
            });
            matched
        });
        let selected_id = self.selected_artifact_id.clone();
        for maybe_id in dirty_ids {
            match maybe_id {
                Some(id) => self
                    .db_artifacts
                    .invalidate_artifact(&id, selected_id.as_deref() == Some(id.as_str())),
                None => self.db_artifacts.invalidate_all(selected_id.as_deref()),
            }
        }
        let synced = self.db_artifacts.synced_revision;
        let loaded = self
            .state
            .read(cx)
            .overview_artifacts
            .db
            .as_ref()
            .and_then(|e| {
                let same = e.host_id == chat.0 && e.project_id == chat.1 && e.chat_id == chat.2;
                (same && synced != Some(e.revision)).then(|| {
                    let ids: Vec<String> = e.items.iter().map(|a| a.id.clone()).collect();
                    let versions: Vec<(String, u32, usize)> = e
                        .items
                        .iter()
                        .map(|a| (a.id.clone(), a.version, a.summary_unresolved_annotations()))
                        .collect();
                    (e.revision, ids, versions)
                })
            });
        if let Some((revision, ids, versions)) = loaded {
            let live_update = synced.is_some_and(|synced| revision > synced);
            self.db_artifacts.summary_unresolved_counts.clear();
            for (id, version, unresolved) in &versions {
                self.db_artifacts
                    .summary_unresolved_counts
                    .insert(id.clone(), *unresolved);
                if self
                    .db_artifacts
                    .details
                    .get(id)
                    .is_some_and(|c| c.version != *version)
                {
                    let keep = self.selected_artifact_id.as_deref() == Some(id.as_str());
                    self.db_artifacts.invalidate_artifact(id, keep);
                }
            }
            if live_update
                && let Some(newest) = ids.first()
                && (self.selected_artifact_id.is_none()
                    || !self.db_artifacts.known_ids.contains(newest))
            {
                if let Some(body) = self.reading.last_unsaved_markdown.take()
                    && !self.db_artifacts.details.contains_key(newest)
                {
                    self.db_artifacts.seed_stale(newest.clone(), body);
                }
                self.reading.saved_as(newest);
                self.selected_artifact_id = Some(newest.clone());
                self.artifact_editor.selected_version = None;
            } else if live_update
                && let Some(sel_id) = self.selected_artifact_id.as_deref()
                && let Some(body) = self.reading.last_unsaved_markdown.take()
                && let Some(detail) = self.db_artifacts.details.get_mut(sel_id)
            {
                (detail.content, detail.stale) = (body, true);
            }
            self.db_artifacts.known_ids = ids.into_iter().collect();
            self.db_artifacts.synced_revision = Some(revision);
        }
        let newest = self.state.read(cx).unsaved_artifacts().last();
        if let Some(id) = self.reading.follow(newest.map(unsaved_id))
            && !self.db_artifacts.known_ids.contains(&id)
        {
            self.selected_artifact_id = Some(id);
            self.artifact_editor.selected_version = None;
        }
        if self.state.read(cx).pending_focus_artifact.is_some() {
            let resolved = self.resolved_artifacts(self.state.read(cx));
            self.consume_pending_artifact_focus(&resolved, cx);
        }
    }

    /// Hydrates a single DB artifact's body, version list, and annotations on demand (`#1386`).
    pub(super) fn ensure_selected_artifact_hydrated(
        &mut self,
        art: &ChatArtifact,
        cx: &mut Context<Self>,
    ) {
        if !art.from_db
            || matches!(art.origin, ArtifactOrigin::Writing { .. })
            || !self.db_artifacts.needs_rehydrate(&art.id)
        {
            return;
        }
        let host_id = self.state.read(cx).active_host_id();
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        let req_key = (
            host_id,
            project_id.clone(),
            chat_id.clone(),
            art.id.clone(),
            art.version,
        );
        if self.db_artifacts.detail_requested.as_ref() == Some(&req_key) {
            return;
        }
        self.db_artifacts.detail_requested = Some(req_key.clone());
        let art_id = art.id.clone();
        self.db_artifacts.detail_task = Some(cx.spawn(async move |this, cx| {
            let (pid, cid, aid) = (project_id.clone(), chat_id.clone(), art_id.clone());
            let loaded = cx
                .background_spawn(async move {
                    runtime.read_artifact_with_versions_for_host(host_id, &pid, &cid, &aid, None)
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.db_artifacts.detail_requested.as_ref() != Some(&req_key) {
                    return;
                }
                (
                    pane.db_artifacts.detail_requested,
                    pane.db_artifacts.detail_task,
                ) = (None, None);
                let active_host = pane.state.read(cx).active_host_id();
                let active = pane.active_db_context(cx);
                if active_host != host_id
                    || active.is_none_or(|(p, c, _)| p != project_id || c != chat_id)
                {
                    return;
                }
                let Ok(record) = loaded else {
                    if let Some(d) = pane.db_artifacts.details.get_mut(&art_id) {
                        d.stale = false;
                    }
                    return;
                };
                pane.db_artifacts.detail_reads = pane.db_artifacts.detail_reads.saturating_add(1);
                let latest = u32::try_from(record.summary.version.max(1)).unwrap_or(1);
                let version_count = u32::try_from(record.versions.len())
                    .unwrap_or(latest)
                    .max(latest);
                let summary = Some(record.summary.summary.clone()).filter(|s| !s.trim().is_empty());
                let detail = HydratedArtifactDetail {
                    content: record.content,
                    version: latest,
                    version_count,
                    summary,
                    annotations: record.annotations,
                    stale: false,
                };
                let wait = pane.artifact_annotations.has_pending_db_ops();
                pane.artifact_annotations.deferred_db_sync = wait;
                if !wait {
                    pane.artifact_annotations
                        .sync_artifact_from_db(&art_id, &detail.annotations);
                }
                pane.db_artifacts
                    .summary_unresolved_counts
                    .insert(art_id.clone(), record.summary.unresolved_annotation_count);
                pane.db_artifacts.put_detail(art_id, detail);
                cx.notify();
            });
        }));
    }

    /// Returns a copy-on-write `Arc`-shared resolved artifact list (`#1388`): untouched items reuse
    /// `Arc::clone` with zero `ChatArtifact` body clones; only hydrated/previewed overlays clone.
    pub(super) fn resolved_artifacts(
        &self,
        s: &WorkbenchState,
    ) -> Vec<std::sync::Arc<ChatArtifact>> {
        let shared = s.active_chat_artifact_catalog_keeping_shared(|id| {
            let chat_id = s.active_chat_id.as_deref().unwrap_or_default();
            self.artifact_editor
                .draft_for(chat_id, id)
                .is_some_and(|d| d.has_feedback())
                || self.artifact_editor.selected_version.is_some()
        });
        let host_id = s.active_host_id();
        let git_rev = s.git_revision;
        let selected_idx = match &self.selected_artifact_id {
            Some(id) => shared.iter().position(|art| art.id == *id),
            None => (!shared.is_empty()).then_some(0),
        };
        let mut catalog = Vec::with_capacity(shared.len());
        for (idx, shared_art) in shared.iter().enumerate() {
            let hydrated = (shared_art.from_db && shared_art.is_metadata_only())
                .then(|| self.db_artifacts.details.get(&shared_art.id))
                .flatten();
            let ws_overlay = match &shared_art.origin {
                ArtifactOrigin::WorkspaceFile { resource, .. } => {
                    if matches!(shared_art.kind, "Image" | "Audio" | "Video") {
                        workspace_media_manifest_json(resource, &shared_art.lang)
                    } else {
                        self.workspace_previews
                            .get(host_id, resource, git_rev)
                            .and_then(|res| res.as_ref().ok().cloned())
                    }
                }
                _ => None,
            };
            let version_override = self
                .artifact_editor
                .selected_version
                .filter(|_| selected_idx == Some(idx));
            if hydrated.is_none() && ws_overlay.is_none() && version_override.is_none() {
                catalog.push(std::sync::Arc::clone(shared_art));
                continue;
            }
            let mut art = (**shared_art).clone();
            if let Some(detail) = hydrated {
                art.markdown.clone_from(&detail.content);
                art.version = detail.version;
                art.version_count = detail.version_count;
                if detail.summary.is_some() {
                    art.summary.clone_from(&detail.summary);
                }
                art.origin = ArtifactOrigin::Db;
            }
            if let Some(text) = ws_overlay {
                art.markdown = text;
            }
            if let Some(version) = version_override
                && (1..=art.version_count).contains(&version)
            {
                if art.from_db {
                    if let Some((content, summary)) =
                        self.db_artifacts.versions.get(&(art.id.clone(), version))
                    {
                        art.markdown.clone_from(content);
                        art.version = version;
                        if summary.is_some() {
                            art.summary.clone_from(summary);
                        }
                        art.origin = ArtifactOrigin::Db;
                    }
                } else if let Some(content) = art.version_content(version).map(str::to_owned) {
                    art.markdown = content;
                    art.version = version;
                }
            }
            catalog.push(std::sync::Arc::new(art));
        }
        catalog
    }
}
