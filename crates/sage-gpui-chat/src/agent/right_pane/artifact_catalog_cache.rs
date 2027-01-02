//! Right-pane async DB search & version hydration over core `SharedArtifactCatalog` (`#1386`-`#1388`).

use gpui::{AppContext as _, Context};
use sage_core::artifacts::MAX_ARTIFACTS_PER_CHAT;

pub use sage_gpui_core::artifacts::{
    ArtifactCatalogKey, OlderArtifactScanArgs, SharedArtifactCatalog,
    scan_older_page_artifacts_streaming,
};

use super::AgentRightPane;

impl AgentRightPane {
    pub(super) fn sync_explorer_db_search(&mut self, query: &str, cx: &mut Context<Self>) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.artifact_explorer.db_search_key = None;
            self.artifact_explorer.db_search_hits.clear();
            self.artifact_explorer.db_search_task = None;
            return;
        }
        let (host_id, rev) = {
            let s = self.state.read(cx);
            (s.active_host_id(), s.artifacts_revision)
        };
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        let key = (
            host_id,
            project_id.clone(),
            chat_id.clone(),
            rev,
            trimmed.to_owned(),
        );
        if self.artifact_explorer.db_search_key.as_ref() == Some(&key) {
            return;
        }
        self.artifact_explorer.db_search_key = Some(key.clone());
        let q = trimmed.to_owned();
        self.artifact_explorer.db_search_task = Some(cx.spawn(async move |this, cx| {
            let ids = cx
                .background_spawn(async move {
                    runtime
                        .search_chat_artifact_ids_for_host(
                            host_id,
                            &project_id,
                            &chat_id,
                            &q,
                            MAX_ARTIFACTS_PER_CHAT,
                        )
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.artifact_explorer.db_search_key.as_ref() != Some(&key) {
                    return;
                }
                pane.artifact_explorer.db_search_task = None;
                pane.artifact_explorer.db_search_hits = ids.into_iter().collect();
                cx.notify();
            });
        }));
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
        let host_id = self.state.read(cx).active_host_id();
        let Some((project_id, chat_id, runtime)) = self.active_db_context(cx) else {
            return;
        };
        self.db_artifacts.version_requested = Some(key.clone());
        self.db_artifacts.version_task = Some(cx.spawn(async move |this, cx| {
            let (chat, wanted) = ((host_id, project_id.clone(), chat_id.clone()), key.clone());
            let loaded = cx
                .background_spawn(async move {
                    runtime.read_artifact_with_versions_for_host(
                        host_id,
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
                let active_host = pane.state.read(cx).active_host_id();
                let active = pane.active_db_context(cx);
                if active.is_none_or(|(project, id, _)| (active_host, project, id) != chat) {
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
}
