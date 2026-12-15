//! Off-thread `artifacts.db` loading, version switching (`v1..vN`), and DB-first artifact
//! resolution for `AgentRightPane` (never performs synchronous SQLite I/O inside `render()`).

use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::TurnProjection;
use sage_core::artifacts::ArtifactAnnotation;

use crate::state::{PendingArtifactFocus, WorkbenchState};

use super::AgentRightPane;
use super::artifact_catalog::{
    merge_chat_artifacts, record_to_chat_artifact, scan_older_turn_pages,
};
use super::artifacts::ChatArtifact;

type ChatCacheKey = (String, String, u64, u64);

const MAX_INITIAL_OLDER_ARTIFACT_PAGES: usize = 32;
const MAX_EXTRA_OLDER_ARTIFACT_PAGES: usize = 16;

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    pub(super) loaded_key: Option<ChatCacheKey>,
    requested_key: Option<ChatCacheKey>,
    pub(super) db_artifacts: Vec<ChatArtifact>,
    pub(super) older_turns: Vec<TurnProjection>,
    pub(super) next_older_cursor: Option<PageCursor>,
    pub(super) loading_older: bool,
    pub(super) db_versions: HashMap<(String, u32), (String, Option<String>)>,
    version_requested: Option<(String, u32)>,
    load_task: Option<Task<()>>,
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
            .is_some_and(|(p, c, _, _)| p == project_id && c == chat_id)
    }
}

fn matches_focus(art: &ChatArtifact, focus: &PendingArtifactFocus) -> bool {
    match focus {
        PendingArtifactFocus::Id(id) => art.id == *id,
        PendingArtifactFocus::DiagramSource(src) => {
            let target = src.trim();
            !target.is_empty() && art.markdown.trim() == target
        }
    }
}

impl AgentRightPane {
    /// Schedules an off-thread `artifacts.db` + bounded older-turns scan whenever
    /// `(project_id, chat_id, artifacts_revision, projection_revision)` changes (`V2`).
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        let (project_id, chat_id, rev, proj_rev, start_cursor, runtime) = {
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
                s.projection_revision,
                cursor,
                s.runtime.clone(),
            )
        };
        let (Some(project_id), Some(chat_id)) = (project_id, chat_id) else {
            if self.db_artifacts.loaded_key.is_some() || self.db_artifacts.requested_key.is_some() {
                self.db_artifacts.clear();
            }
            return;
        };
        let key = (project_id.clone(), chat_id.clone(), rev, proj_rev);
        if self.db_artifacts.loaded_key.as_ref() == Some(&key)
            || self.db_artifacts.requested_key.as_ref() == Some(&key)
        {
            return;
        }
        let chat_switched = self
            .db_artifacts
            .loaded_key
            .as_ref()
            .is_some_and(|(p, c, _, _)| p != &project_id || c != &chat_id);
        if chat_switched {
            self.db_artifacts.clear();
            self.selected_artifact_id = None;
            self.artifact_editor.selected_version = None;
            self.artifact_annotations.reset_for_chat_switch();
            self.artifact_explorer.reset_for_chat_switch();
        }
        self.db_artifacts.requested_key = Some(key.clone());
        let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
        self.db_artifacts.load_task = Some(cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let summaries = runtime.list_chat_artifacts(&pid_bg, &cid_bg).ok()?;
                    let mut artifacts = Vec::with_capacity(summaries.len());
                    let mut seen_ids = HashSet::with_capacity(summaries.len());
                    let mut annotations: Vec<ArtifactAnnotation> = Vec::new();
                    for summary in summaries {
                        if !seen_ids.insert(summary.id.clone()) {
                            continue;
                        }
                        if let Ok(record) =
                            runtime.read_artifact_with_versions(&pid_bg, &cid_bg, &summary.id, None)
                        {
                            artifacts.push(record_to_chat_artifact(&record));
                            annotations.extend(record.annotations);
                        }
                    }
                    let (older_turns, next_cursor) = scan_older_turn_pages(
                        &runtime,
                        &pid_bg,
                        &cid_bg,
                        start_cursor,
                        MAX_INITIAL_OLDER_ARTIFACT_PAGES,
                    );
                    Some((artifacts, annotations, older_turns, next_cursor))
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.db_artifacts.load_task = None;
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
                let prev_rev = pane.db_artifacts.loaded_key.as_ref().map(|(_, _, r, _)| *r);
                let prev_ids: HashSet<String> = pane
                    .db_artifacts
                    .db_artifacts
                    .iter()
                    .map(|a| a.id.clone())
                    .collect();
                if let Some((artifacts, annotations, older_turns, next_cursor)) = fetched {
                    let live_update = prev_rev.is_some_and(|r| rev > r);
                    if live_update {
                        pane.db_artifacts.db_versions.clear();
                    }
                    if !artifacts.is_empty() || chat_switched || live_update {
                        pane.artifact_annotations.sync_from_db(&annotations);
                    }
                    if live_update
                        && let Some(newest) = artifacts.first()
                        && (pane.selected_artifact_id.is_none() || !prev_ids.contains(&newest.id))
                    {
                        pane.selected_artifact_id = Some(newest.id.clone());
                        pane.artifact_editor.selected_version = None;
                    }
                    pane.db_artifacts.db_artifacts = artifacts;
                    pane.db_artifacts.older_turns = older_turns;
                    pane.db_artifacts.next_older_cursor = next_cursor;
                }
                pane.db_artifacts.loaded_key = Some(key);
                let resolved = pane.resolved_artifacts(pane.state.read(cx));
                let overview_rows: Vec<(String, &'static str)> = resolved
                    .iter()
                    .take(5)
                    .map(|a| (a.title.clone(), a.kind))
                    .collect();
                pane.state.update(cx, |s, _| {
                    s.overview_artifacts_cache = Some((chat_id.clone(), overview_rows));
                });
                pane.consume_pending_artifact_focus(&resolved, cx);
                cx.notify();
            });
        }));
    }

    /// Loads another bounded batch of older transcript pages when a chat exceeds 32 pages (`V2`).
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
        let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
        self.db_artifacts.older_task = Some(cx.spawn(async move |this, cx| {
            let (more_turns, next_cursor) = cx
                .background_executor()
                .spawn(async move {
                    scan_older_turn_pages(
                        &runtime,
                        &pid_bg,
                        &cid_bg,
                        Some(cursor),
                        MAX_EXTRA_OLDER_ARTIFACT_PAGES,
                    )
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.db_artifacts.loading_older = false;
                pane.db_artifacts.older_task = None;
                if pane.db_artifacts.matches_chat(&project_id, &chat_id) {
                    pane.db_artifacts.older_turns.extend(more_turns);
                    pane.db_artifacts.next_older_cursor = next_cursor;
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
        let older_turns: &[TurnProjection] = if let (Some(pid), Some(cid)) = (pid, cid)
            && self.db_artifacts.matches_chat(pid, cid)
        {
            self.db_artifacts.older_turns.as_slice()
        } else {
            &[]
        };
        merge_chat_artifacts(&db_items, loaded, &repo_changes, older_turns)
    }

    /// Applies any queued `PendingArtifactFocus` (from `DiagramCanvas` `Open in Artifacts`).
    pub(super) fn consume_pending_artifact_focus(
        &mut self,
        artifacts: &[ChatArtifact],
        cx: &mut Context<Self>,
    ) {
        let has_pending = self.state.read(cx).pending_focus_artifact.is_some();
        if !has_pending {
            return;
        }
        if artifacts.is_empty() && self.db_artifacts.load_task.is_some() {
            return;
        }
        let Some(focus) = self
            .state
            .update(cx, |s, _| s.pending_focus_artifact.take())
        else {
            return;
        };
        if let Some(found) = artifacts.iter().find(|a| matches_focus(a, &focus)) {
            self.selected_artifact_id = Some(found.id.clone());
            self.artifact_explorer.open = false;
            self.artifact_editor.selected_version = None;
            self.artifact_editor.open_menu = None;
            self.artifact_editor.active_selection = None;
        }
    }
}
