use std::collections::{HashMap, HashSet};

use gpui::{AppContext as _, Context, Task};

use crate::state::WorkbenchState;

use super::AgentRightPane;
use super::artifact_model::ArtifactOrigin;
use super::artifact_writing::unsaved_id;
use super::artifacts::ChatArtifact;
use super::workspace_preview_cache::workspace_media_manifest_json;

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    synced_chat: Option<(String, String)>,
    synced_revision: Option<u64>,
    known_ids: HashSet<String>,
    versions: HashMap<(String, u32), (String, Option<String>)>,
    version_requested: Option<(String, u32)>,
    version_task: Option<Task<()>>,
}

impl AgentRightPane {
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.sync_overview_db_artifacts_async(cx));
        let chat = self
            .active_db_context(cx)
            .map(|(project, chat, _)| (project, chat));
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
        let synced = self.db_artifacts.synced_revision;
        let loaded = self.state.read(cx).overview_artifacts.db.as_ref();
        let loaded = loaded
            .filter(|(project, id, revision, ..)| {
                (project, id) == (&chat.0, &chat.1) && synced != Some(*revision)
            })
            .map(|(_, _, revision, items, notes)| {
                let ids: Vec<String> = items.iter().map(|a| a.id.clone()).collect();
                (*revision, ids, notes.clone())
            });
        if let Some((revision, ids, notes)) = loaded {
            let live_update = synced.is_some_and(|synced| revision > synced);
            if live_update {
                self.db_artifacts.versions.clear();
            }
            if !ids.is_empty() || chat_switched || live_update {
                let wait = !chat_switched && self.artifact_annotations.has_pending_db_ops();
                self.artifact_annotations.deferred_db_sync = wait;
                if !wait {
                    self.artifact_annotations.sync_from_db(&notes);
                }
            }
            if live_update
                && let Some(newest) = ids.first()
                && (self.selected_artifact_id.is_none()
                    || !self.db_artifacts.known_ids.contains(newest))
            {
                self.reading.saved_as(newest);
                self.selected_artifact_id = Some(newest.clone());
                self.artifact_editor.selected_version = None;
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
        let resolved = self.resolved_artifacts(self.state.read(cx));
        self.consume_pending_artifact_focus(&resolved, cx);
    }

    pub(super) fn load_artifact_version_async(
        &mut self,
        id: String,
        version: u32,
        cx: &mut Context<Self>,
    ) {
        let key = (id, version);
        if self.db_artifacts.versions.contains_key(&key)
            || self.db_artifacts.version_requested.as_ref() == Some(&key)
        {
            return;
        }
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        self.db_artifacts.version_requested = Some(key.clone());
        self.db_artifacts.version_task = Some(cx.spawn(async move |this, cx| {
            let (chat, wanted) = ((project_id.clone(), chat_id.clone()), key.clone());
            let loaded = cx
                .background_spawn(async move {
                    runtime.read_artifact_with_versions(
                        &project_id,
                        &chat_id,
                        &wanted.0,
                        Some(i64::from(version)),
                    )
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.db_artifacts.version_task = None;
                if pane.db_artifacts.version_requested.as_ref() == Some(&key) {
                    pane.db_artifacts.version_requested = None;
                }
                let active = pane.active_db_context(cx);
                if active.is_none_or(|(project, id, _)| (project, id) != chat) {
                    return;
                }
                let Ok(record) = loaded else {
                    return;
                };
                if pane.selected_artifact_id.as_ref() == Some(&key.0)
                    && pane.artifact_editor.selected_version == Some(version)
                {
                    pane.artifact_editor.pending_sync_editor = Some(record.content.clone());
                }
                let summary = Some(record.summary.summary).filter(|s| !s.trim().is_empty());
                pane.db_artifacts
                    .versions
                    .insert(key, (record.content, summary));
                cx.notify();
            });
        }));
    }

    pub(super) fn resolved_artifacts(&self, s: &WorkbenchState) -> Vec<ChatArtifact> {
        let mut catalog = s.active_chat_artifact_catalog_keeping(|id| {
            let chat_id = s.active_chat_id.as_deref().unwrap_or_default();
            self.artifact_editor
                .draft_for(chat_id, id)
                .is_some_and(|d| d.has_feedback())
                || self.artifact_editor.selected_version.is_some()
        });
        let git_rev = s.git_revision;
        for art in &mut catalog {
            let ArtifactOrigin::WorkspaceFile { resource, .. } = &art.origin else {
                continue;
            };
            if matches!(art.kind, "Image" | "Audio" | "Video") {
                if let Some(manifest) = workspace_media_manifest_json(resource, &art.lang) {
                    art.markdown = manifest;
                }
            } else if let Some(entry) = self.workspace_previews.get(resource, git_rev) {
                art.markdown = match entry {
                    Ok(text) => text.clone(),
                    Err(err) => format!("Preview unavailable: {err}"),
                };
            }
        }
        let selected = match &self.selected_artifact_id {
            Some(id) => catalog.iter_mut().find(|art| art.id == *id),
            None => catalog.first_mut(),
        };
        if let Some(version) = self.artifact_editor.selected_version
            && let Some(art) = selected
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
                }
            } else if let Some(content) = art.version_content(version).map(str::to_owned) {
                art.markdown = content;
                art.version = version;
            }
        }
        catalog
    }
}
