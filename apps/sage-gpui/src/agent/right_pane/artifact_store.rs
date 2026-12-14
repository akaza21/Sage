//! Off-thread `artifacts.db` loading, version switching (`v1..vN`), and DB-first artifact
//! resolution for `AgentRightPane` (never performs synchronous SQLite I/O inside `render()`).

use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};
use sage_core::artifacts::{ArtifactAnnotation, ArtifactKind, ArtifactRecord};

use crate::state::{PendingArtifactFocus, WorkbenchState};

use super::AgentRightPane;
use super::artifacts::{ChatArtifact, MAX_ARTIFACTS, collect_artifacts};

type ChatCacheKey = (String, String, u64);

#[derive(Default)]
pub(super) struct DbArtifactsCache {
    pub(super) loaded_key: Option<ChatCacheKey>,
    requested_key: Option<ChatCacheKey>,
    pub(super) db_artifacts: Vec<ChatArtifact>,
    pub(super) db_versions: HashMap<(String, u32), (String, Option<String>)>,
    version_requested: Option<(String, u32)>,
    load_task: Option<Task<()>>,
    version_task: Option<Task<()>>,
}

impl DbArtifactsCache {
    pub(super) fn clear(&mut self) {
        self.loaded_key = None;
        self.requested_key = None;
        self.db_artifacts.clear();
        self.db_versions.clear();
        self.version_requested = None;
        self.load_task = None;
        self.version_task = None;
    }

    pub(super) fn matches_chat(&self, project_id: &str, chat_id: &str) -> bool {
        self.loaded_key
            .as_ref()
            .is_some_and(|(p, c, _)| p == project_id && c == chat_id)
    }
}

pub(super) fn db_kind_label(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Markdown => "Markdown",
        ArtifactKind::Mermaid => "Mermaid",
        ArtifactKind::Svg => "SVG",
        ArtifactKind::Html => "HTML",
        ArtifactKind::Csv => "CSV",
        ArtifactKind::Code => "Code",
        ArtifactKind::Image => "Image",
        ArtifactKind::Audio => "Audio",
        ArtifactKind::Video => "Video",
    }
}

fn db_kind_lang(kind: ArtifactKind, language: Option<&str>) -> String {
    if kind == ArtifactKind::Code {
        language
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("text")
            .to_owned()
    } else {
        kind.as_str().to_owned()
    }
}

fn record_to_chat_artifact(record: &ArtifactRecord) -> ChatArtifact {
    let summary =
        (!record.summary.summary.trim().is_empty()).then(|| record.summary.summary.clone());
    let latest = u32::try_from(record.summary.version.max(1)).unwrap_or(1);
    let version_count = u32::try_from(record.versions.len())
        .unwrap_or(latest)
        .max(latest);
    let version = u32::try_from(record.requested_version.max(1))
        .unwrap_or(latest)
        .clamp(1, version_count);
    ChatArtifact {
        id: record.summary.id.clone(),
        title: record.summary.title.clone(),
        kind: db_kind_label(record.summary.kind),
        lang: db_kind_lang(record.summary.kind, record.summary.language.as_deref()),
        markdown: record.content.clone(),
        version,
        version_count,
        summary,
        from_db: true,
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
    /// Schedules an off-thread `artifacts.db` fetch whenever `(project_id, chat_id, artifacts_revision)`
    /// changes. Safe to call from `render()` and state observers.
    pub(super) fn sync_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        let (project_id, chat_id, rev, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.active_chat_id.clone(),
                s.artifacts_revision,
                s.runtime.clone(),
            )
        };
        let (Some(project_id), Some(chat_id)) = (project_id, chat_id) else {
            if self.db_artifacts.loaded_key.is_some() || self.db_artifacts.requested_key.is_some() {
                self.db_artifacts.clear();
            }
            return;
        };
        let key = (project_id.clone(), chat_id.clone(), rev);
        if self.db_artifacts.loaded_key.as_ref() == Some(&key)
            || self.db_artifacts.requested_key.as_ref() == Some(&key)
        {
            return;
        }
        let chat_switched = self
            .db_artifacts
            .loaded_key
            .as_ref()
            .is_some_and(|(p, c, _)| p != &project_id || c != &chat_id);
        if chat_switched {
            self.db_artifacts.clear();
            self.selected_artifact_id = None;
            self.artifact_editor.selected_version = None;
            self.artifact_annotations.reset_for_chat_switch();
        }
        self.db_artifacts.requested_key = Some(key.clone());
        let (pid_bg, cid_bg) = (project_id.clone(), chat_id.clone());
        self.db_artifacts.load_task = Some(cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let summaries = runtime.list_chat_artifacts(&pid_bg, &cid_bg).ok()?;
                    let mut artifacts = Vec::with_capacity(summaries.len().min(MAX_ARTIFACTS));
                    let mut seen_ids = HashSet::with_capacity(summaries.len().min(MAX_ARTIFACTS));
                    let mut annotations: Vec<ArtifactAnnotation> = Vec::new();
                    for summary in summaries.into_iter().take(MAX_ARTIFACTS) {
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
                    Some((artifacts, annotations))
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
                        && (pane.selected_artifact_id.is_none() || !prev_ids.contains(&newest.id))
                    {
                        pane.selected_artifact_id = Some(newest.id.clone());
                        pane.artifact_editor.selected_version = None;
                    }
                    pane.db_artifacts.db_artifacts = artifacts;
                }
                pane.db_artifacts.loaded_key = Some(key);
                let resolved = pane.resolved_artifacts(pane.state.read(cx));
                pane.consume_pending_artifact_focus(&resolved, cx);
                cx.notify();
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

    /// Returns persisted `artifacts.db` records FIRST for the active chat (applying any selected
    /// historical version override), falling back cleanly to transcript-extracted artifacts.
    pub(super) fn resolved_artifacts(&self, s: &WorkbenchState) -> Vec<ChatArtifact> {
        let (pid, cid) = (
            s.active_project.as_ref().map(|p| p.id.as_str()),
            s.active_chat_id.as_deref(),
        );
        if let (Some(pid), Some(cid)) = (pid, cid)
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
            return self
                .db_artifacts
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
                .collect();
        }
        cid.and_then(|id| s.chat_pages.get(id))
            .map(collect_artifacts)
            .unwrap_or_default()
    }

    pub(super) fn resolved_artifacts_count(&self, s: &WorkbenchState) -> usize {
        let (pid, cid) = (
            s.active_project.as_ref().map(|p| p.id.as_str()),
            s.active_chat_id.as_deref(),
        );
        if let (Some(pid), Some(cid)) = (pid, cid)
            && self.db_artifacts.matches_chat(pid, cid)
            && !self.db_artifacts.db_artifacts.is_empty()
        {
            return self.db_artifacts.db_artifacts.len();
        }
        cid.and_then(|id| s.chat_pages.get(id))
            .map(collect_artifacts)
            .map_or(0, |a| a.len())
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
            self.artifact_editor.selected_version = None;
            self.artifact_editor.open_menu = None;
            self.artifact_editor.active_selection = None;
        }
    }
}
