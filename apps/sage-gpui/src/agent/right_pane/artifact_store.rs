//! Thin right-pane UI bridge over `WorkbenchState::overview_artifacts` (`R5`/`X8`), owning ONLY
//! historical version overrides (`v1..vN`) and per-pane selection/annotation sync.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};

use crate::state::WorkbenchState;

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

type SyncedDbKey = (String, String, u64);

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    synced_chat: Option<(String, String)>,
    synced_db_key: Option<SyncedDbKey>,
    prev_db_ids: HashSet<String>,
    pub(super) db_versions: HashMap<(String, u32), (String, Option<String>)>,
    version_requested: Option<(String, u32)>,
    version_task: Option<Task<()>>,
}

impl DbArtifactsCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl AgentRightPane {
    /// Delegates loading to the SINGLE state-owned artifact loader (`WorkbenchState`) and syncs
    /// pane-local UI state (selection, annotations, version cache) when the state catalog changes.
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.sync_overview_db_artifacts_async(cx));
        let prev_synced_key = self.db_artifacts.synced_db_key.clone();
        let (chat_key, db_snapshot) = {
            let s = self.state.read(cx);
            let ck = s
                .active_project
                .as_ref()
                .map(|p| p.id.clone())
                .zip(s.active_chat_id.clone());
            let snap = s
                .overview_artifacts
                .db
                .as_ref()
                .and_then(|(p, c, r, items, anns)| {
                    let key = (p.clone(), c.clone(), *r);
                    (prev_synced_key.as_ref() != Some(&key)).then(|| {
                        (
                            key,
                            items.first().map(|a| a.id.clone()),
                            items.iter().map(|a| a.id.clone()).collect::<HashSet<_>>(),
                            anns.clone(),
                        )
                    })
                });
            (ck, snap)
        };
        let Some(chat_key) = chat_key else {
            if self.db_artifacts.synced_chat.is_some() {
                self.db_artifacts.clear();
            }
            return;
        };
        let chat_switched = self.db_artifacts.synced_chat.as_ref() != Some(&chat_key);
        if chat_switched {
            self.db_artifacts.clear();
            self.db_artifacts.synced_chat = Some(chat_key.clone());
            self.selected_artifact_id = None;
            self.artifact_editor.selected_version = None;
            self.artifact_annotations.reset_for_chat_switch();
            self.artifact_explorer.reset_for_chat_switch();
        }
        if let Some((db_key, newest_id, next_ids, anns)) = db_snapshot
            && db_key.0 == chat_key.0
            && db_key.1 == chat_key.1
            && self.db_artifacts.synced_db_key.as_ref() != Some(&db_key)
        {
            let prev_rev = self.db_artifacts.synced_db_key.as_ref().map(|(_, _, r)| *r);
            let live_update = prev_rev.is_some_and(|r| db_key.2 > r);
            if live_update {
                self.db_artifacts.db_versions.clear();
            }
            if !next_ids.is_empty() || chat_switched || live_update {
                if chat_switched || !self.artifact_annotations.has_pending_db_ops() {
                    self.artifact_annotations.deferred_db_sync = false;
                    self.artifact_annotations.sync_from_db(&anns);
                } else {
                    self.artifact_annotations.deferred_db_sync = true;
                }
            }
            if live_update
                && let Some(newest) = newest_id
                && (self.selected_artifact_id.is_none()
                    || !self.db_artifacts.prev_db_ids.contains(&newest))
            {
                self.selected_artifact_id = Some(newest);
                self.artifact_editor.selected_version = None;
            }
            self.db_artifacts.prev_db_ids = next_ids;
            self.db_artifacts.synced_db_key = Some(db_key);
        }
        let resolved = self.resolved_artifacts(self.state.read(cx));
        self.consume_pending_artifact_focus(&resolved, cx);
    }

    pub(super) fn load_more_older_artifacts_async(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.load_more_older_artifacts_async(cx));
    }

    /// Loads a historical version (`v1..vN`) of a persisted DB artifact off-thread.
    pub(super) fn load_artifact_version_async(
        &mut self,
        art_id: String,
        version: u32,
        cx: &mut Context<Self>,
    ) {
        let v_key = (art_id.clone(), version);
        if self.db_artifacts.db_versions.contains_key(&v_key)
            || self.db_artifacts.version_requested.as_ref() == Some(&v_key)
        {
            return;
        }
        let (project_id, chat_id, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.active_chat_id.clone(),
                s.runtime.clone(),
            )
        };
        let (Some(project_id), Some(chat_id)) = (project_id, chat_id) else {
            return;
        };
        self.db_artifacts.version_requested = Some(v_key.clone());
        let (pid_bg, cid_bg, aid_bg) = (project_id.clone(), chat_id.clone(), art_id.clone());
        self.db_artifacts.version_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .read_artifact_with_versions(
                            &pid_bg,
                            &cid_bg,
                            &aid_bg,
                            Some(i64::from(version)),
                        )
                        .ok()
                        .map(|rec| {
                            let summary = (!rec.summary.summary.trim().is_empty())
                                .then_some(rec.summary.summary);
                            (rec.content, summary)
                        })
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.db_artifacts.version_task = None;
                if pane.db_artifacts.version_requested.as_ref() == Some(&v_key) {
                    pane.db_artifacts.version_requested = None;
                }
                let still_active = {
                    let s = pane.state.read(cx);
                    s.active_project
                        .as_ref()
                        .is_some_and(|p| p.id == project_id)
                        && s.active_chat_id.as_deref() == Some(chat_id.as_str())
                };
                if !still_active {
                    return;
                }
                if let Some((content, summary)) = loaded {
                    pane.db_artifacts
                        .db_versions
                        .insert(v_key, (content.clone(), summary));
                    if pane.selected_artifact_id.as_deref() == Some(art_id.as_str())
                        && pane.artifact_editor.selected_version == Some(version)
                    {
                        pane.artifact_editor.pending_sync_editor = Some(content);
                    }
                    cx.notify();
                }
            });
        }));
    }

    /// Reads directly from `WorkbenchState::active_chat_artifact_catalog()` (`R5`/`X8`) and
    /// overlays any selected historical DB version (`v1..vN`) for the active artifact.
    pub(super) fn resolved_artifacts(&self, s: &WorkbenchState) -> Vec<ChatArtifact> {
        let mut catalog = s.active_chat_artifact_catalog();
        let Some(sel_ver) = self.artifact_editor.selected_version else {
            return catalog;
        };
        let sel_id = self
            .selected_artifact_id
            .clone()
            .or_else(|| catalog.first().map(|a| a.id.clone()));
        for art in &mut catalog {
            if art.from_db
                && sel_id.as_deref() == Some(art.id.as_str())
                && sel_ver >= 1
                && sel_ver <= art.version_count
                && let Some((content, summary)) = self
                    .db_artifacts
                    .db_versions
                    .get(&(art.id.clone(), sel_ver))
            {
                art.markdown = content.clone();
                art.version = sel_ver;
                if summary.is_some() {
                    art.summary = summary.clone();
                }
            }
        }
        catalog
    }
}
