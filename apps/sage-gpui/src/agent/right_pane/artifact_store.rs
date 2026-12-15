//! Off-thread `artifacts.db` loading, version switching (`v1..vN`), and DB-first artifact
//! resolution for `AgentRightPane` (never performs synchronous SQLite I/O inside `render()`).

use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};
use sage_acp_protocol::intent::PageCursor;

use crate::state::WorkbenchState;

use super::AgentRightPane;
use super::artifact_catalog::merge_chat_artifacts;
use super::artifact_sync::{load_db_artifacts_and_annotations, scan_older_page_artifacts};
use super::artifacts::ChatArtifact;

type DbCacheKey = (String, String, u64);
type OlderScanKey = (String, String, Option<PageCursor>);

const MAX_INITIAL_OLDER_ARTIFACT_PAGES: usize = 32;
const MAX_EXTRA_OLDER_ARTIFACT_PAGES: usize = 16;
const MAX_OLDER_ARTIFACTS: usize = 256;

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    pub(super) loaded_key: Option<DbCacheKey>,
    requested_key: Option<DbCacheKey>,
    older_loaded_key: Option<OlderScanKey>,
    older_requested_key: Option<OlderScanKey>,
    pub(super) db_artifacts: Vec<ChatArtifact>,
    pub(super) older_artifacts: Vec<ChatArtifact>,
    pub(super) next_older_cursor: Option<PageCursor>,
    pub(super) loading_older: bool,
    pub(super) db_versions: HashMap<(String, u32), (String, Option<String>)>,
    version_requested: Option<(String, u32)>,
    pub(super) load_task: Option<Task<()>>,
    older_task: Option<Task<()>>,
    version_task: Option<Task<()>>,
}

impl DbArtifactsCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn matches_chat(&self, project_id: &str, chat_id: &str) -> bool {
        self.loaded_key
            .as_ref()
            .is_some_and(|(p, c, _)| p == project_id && c == chat_id)
            || self
                .older_loaded_key
                .as_ref()
                .is_some_and(|(p, c, _)| p == project_id && c == chat_id)
    }
}

impl AgentRightPane {
    /// Schedules off-thread `artifacts.db` loading keyed ONLY on `(project, chat, artifacts_revision)`
    /// and bounded older-page artifact extraction keyed ONLY on `(project, chat, start_cursor)` (`X5`),
    /// so `projection_revision` bumps during streaming never re-scan 32 pages or wipe `"Load older"`.
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        let (project_id, chat_id, rev, start_cursor, runtime) = {
            let s = self.state.read(cx);
            let cid = s.active_chat_id.clone();
            let cursor = cid
                .as_deref()
                .and_then(|id| s.chat_pages.get(id))
                .and_then(|l| l.page.next_cursor.clone());
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                cid,
                s.artifacts_revision,
                cursor,
                s.runtime.clone(),
            )
        };
        let (Some(project_id), Some(chat_id)) = (project_id, chat_id) else {
            if self.db_artifacts.loaded_key.is_some()
                || self.db_artifacts.requested_key.is_some()
                || self.db_artifacts.older_loaded_key.is_some()
            {
                self.db_artifacts.clear();
            }
            return;
        };
        let chat_switched = self
            .db_artifacts
            .loaded_key
            .as_ref()
            .is_some_and(|(p, c, _)| p != &project_id || c != &chat_id)
            || self
                .db_artifacts
                .older_loaded_key
                .as_ref()
                .is_some_and(|(p, c, _)| p != &project_id || c != &chat_id);
        if chat_switched {
            self.db_artifacts.clear();
            self.selected_artifact_id = None;
            self.artifact_editor.selected_version = None;
            self.artifact_annotations.reset_for_chat_switch();
            self.artifact_explorer.reset_for_chat_switch();
        }
        let db_key = (project_id.clone(), chat_id.clone(), rev);
        if self.db_artifacts.loaded_key.as_ref() != Some(&db_key)
            && self.db_artifacts.requested_key.as_ref() != Some(&db_key)
        {
            self.db_artifacts.requested_key = Some(db_key.clone());
            let (pid_bg, cid_bg, rt_bg) = (project_id.clone(), chat_id.clone(), runtime.clone());
            let (pid_done, cid_done) = (project_id.clone(), chat_id.clone());
            self.db_artifacts.load_task = Some(cx.spawn(async move |this, cx| {
                let fetched = cx
                    .background_executor()
                    .spawn(
                        async move { load_db_artifacts_and_annotations(&rt_bg, &pid_bg, &cid_bg) },
                    )
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.db_artifacts.load_task = None;
                    let still_active = {
                        let s = pane.state.read(cx);
                        s.active_project.as_ref().is_some_and(|p| p.id == pid_done)
                            && s.active_chat_id.as_deref() == Some(cid_done.as_str())
                    };
                    if !still_active {
                        return;
                    }
                    let prev_rev = pane.db_artifacts.loaded_key.as_ref().map(|(_, _, r)| *r);
                    let prev_ids: HashSet<String> = pane
                        .db_artifacts
                        .db_artifacts
                        .iter()
                        .map(|a| a.id.clone())
                        .collect();
                    if let Some((artifacts, annotations)) = fetched {
                        let live_update = prev_rev.is_some_and(|r| rev > r);
                        if live_update {
                            pane.db_artifacts.db_versions.clear();
                        }
                        if !artifacts.is_empty() || chat_switched || live_update {
                            pane.artifact_annotations.sync_from_db(&annotations);
                        }
                        if live_update
                            && let Some(newest) = artifacts.first()
                            && (pane.selected_artifact_id.is_none()
                                || !prev_ids.contains(&newest.id))
                        {
                            pane.selected_artifact_id = Some(newest.id.clone());
                            pane.artifact_editor.selected_version = None;
                        }
                        pane.state.update(cx, |s, _| {
                            s.overview_artifacts.db =
                                Some((pid_done.clone(), cid_done.clone(), rev, artifacts.clone()));
                        });
                        pane.db_artifacts.db_artifacts = artifacts;
                    }
                    pane.db_artifacts.loaded_key = Some(db_key);
                    let resolved = pane.resolved_artifacts(pane.state.read(cx));
                    pane.consume_pending_artifact_focus(&resolved, cx);
                    cx.notify();
                });
            }));
        }

        let older_key = (project_id.clone(), chat_id.clone(), start_cursor.clone());
        let same_chat_older_already_loaded = self
            .db_artifacts
            .older_loaded_key
            .as_ref()
            .is_some_and(|(p, c, _)| p == &project_id && c == &chat_id);
        let should_scan_older = !same_chat_older_already_loaded
            || (self.db_artifacts.older_loaded_key.as_ref() != Some(&older_key)
                && self.db_artifacts.older_artifacts.is_empty()
                && start_cursor.is_some());
        if should_scan_older && self.db_artifacts.older_requested_key.as_ref() != Some(&older_key) {
            self.db_artifacts.older_requested_key = Some(older_key.clone());
            let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
            self.db_artifacts.older_task = Some(cx.spawn(async move |this, cx| {
                let (extracted, next_cursor) = cx
                    .background_executor()
                    .spawn(async move {
                        scan_older_page_artifacts(
                            &runtime,
                            &pid_bg,
                            &cid_bg,
                            start_cursor,
                            MAX_INITIAL_OLDER_ARTIFACT_PAGES,
                            MAX_OLDER_ARTIFACTS,
                        )
                    })
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.db_artifacts.older_task = None;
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
                    pane.db_artifacts.older_loaded_key = Some(older_key);
                    pane.db_artifacts.older_artifacts = extracted.clone();
                    pane.db_artifacts.next_older_cursor = next_cursor;
                    pane.state.update(cx, |s, _| {
                        s.overview_artifacts.older =
                            Some((project_id.clone(), chat_id.clone(), extracted));
                    });
                    let resolved = pane.resolved_artifacts(pane.state.read(cx));
                    pane.consume_pending_artifact_focus(&resolved, cx);
                    cx.notify();
                });
            }));
        }
    }

    /// Loads another bounded batch of older transcript pages when a chat exceeds 32 pages (`V2`/`X5`).
    pub(super) fn load_more_older_artifacts_async(&mut self, cx: &mut Context<Self>) {
        if self.db_artifacts.loading_older {
            return;
        }
        let Some(cursor) = self.db_artifacts.next_older_cursor.clone() else {
            return;
        };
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
        self.db_artifacts.loading_older = true;
        let remaining_cap =
            MAX_OLDER_ARTIFACTS.saturating_sub(self.db_artifacts.older_artifacts.len());
        let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
        self.db_artifacts.older_task = Some(cx.spawn(async move |this, cx| {
            let (more_arts, next_cursor) = cx
                .background_executor()
                .spawn(async move {
                    scan_older_page_artifacts(
                        &runtime,
                        &pid_bg,
                        &cid_bg,
                        Some(cursor),
                        MAX_EXTRA_OLDER_ARTIFACT_PAGES,
                        remaining_cap,
                    )
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.db_artifacts.loading_older = false;
                pane.db_artifacts.older_task = None;
                if pane.db_artifacts.matches_chat(&project_id, &chat_id) {
                    pane.db_artifacts.older_artifacts.extend(more_arts);
                    pane.db_artifacts
                        .older_artifacts
                        .truncate(MAX_OLDER_ARTIFACTS);
                    pane.db_artifacts.next_older_cursor = next_cursor;
                    let snapshot = pane.db_artifacts.older_artifacts.clone();
                    pane.state.update(cx, |s, _| {
                        s.overview_artifacts.older =
                            Some((project_id.clone(), chat_id.clone(), snapshot));
                    });
                    cx.notify();
                }
            });
        }));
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

    /// Returns the SINGLE merged per-chat artifact catalog (`AR1`): persisted `artifacts.db`
    /// records (with any selected historical version applied), transcript diagrams/plans/notes
    /// (deduping promoted diagrams), and completed written document/media files from chat edits.
    pub(super) fn resolved_artifacts(&self, s: &WorkbenchState) -> Vec<ChatArtifact> {
        let (pid, cid) = (
            s.active_project.as_ref().map(|p| p.id.as_str()),
            s.active_chat_id.as_deref(),
        );
        let db_items: Vec<ChatArtifact> = if let (Some(pid), Some(cid)) = (pid, cid)
            && self.db_artifacts.matches_chat(pid, cid)
            && !self.db_artifacts.db_artifacts.is_empty()
        {
            let sel_id = self.selected_artifact_id.as_deref().or_else(|| {
                self.db_artifacts
                    .db_artifacts
                    .first()
                    .map(|a| a.id.as_str())
            });
            let sel_ver = self.artifact_editor.selected_version;
            self.db_artifacts
                .db_artifacts
                .iter()
                .map(|art| {
                    if sel_id == Some(art.id.as_str())
                        && let Some(ver) = sel_ver
                        && ver >= 1
                        && ver <= art.version_count
                        && let Some((content, summary)) =
                            self.db_artifacts.db_versions.get(&(art.id.clone(), ver))
                    {
                        let mut cloned = art.clone();
                        cloned.markdown = content.clone();
                        cloned.version = ver;
                        if summary.is_some() {
                            cloned.summary = summary.clone();
                        }
                        cloned
                    } else {
                        art.clone()
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let loaded = cid.and_then(|id| s.chat_pages.get(id));
        let repo_changes = s.flattened_repo_changes();
        let older_artifacts: &[ChatArtifact] = if let (Some(pid), Some(cid)) = (pid, cid)
            && self.db_artifacts.matches_chat(pid, cid)
        {
            self.db_artifacts.older_artifacts.as_slice()
        } else {
            &[]
        };
        merge_chat_artifacts(&db_items, loaded, &repo_changes, older_artifacts)
    }
}
