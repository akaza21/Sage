//! Shared background DB-artifact & older-page artifact loaders (`R5`, `X5`, `X8`) invoked by
//! `WorkbenchState` (`state/async_refresh.rs`).

use std::collections::HashSet;

use sage_acp_protocol::intent::PageCursor;
use sage_core::artifacts::ArtifactAnnotation;
use sage_domain::repository::FileChange;

use crate::runtime::BackendRuntime;

use super::artifact_catalog::{push_edited_file_artifacts, record_to_chat_artifact};
use super::artifacts::{ChatArtifact, collect_artifacts_from_turns};
use crate::ui::copy_and_toast;

/// Walks up to `max_pages` older transcript pages off-thread, stopping early if `stop_cursor`
/// is reached so gap scans after new turns never rescan 32 pages (`R5`/`P2-3`).
pub(crate) fn scan_older_page_artifacts(
    runtime: &BackendRuntime,
    chat: (&str, &str),
    mut cursor: Option<PageCursor>,
    stop_cursor: Option<&PageCursor>,
    repo_changes: &[FileChange],
    max_pages: usize,
    cap: usize,
) -> (Vec<ChatArtifact>, Option<PageCursor>) {
    let (project_id, chat_id) = chat;
    let mut turns = Vec::new();
    let mut pages = 0usize;
    while let Some(next) = cursor.take()
        && pages < max_pages
    {
        if stop_cursor.is_some_and(|stop| stop.as_str() == next.as_str()) {
            cursor = Some(next);
            break;
        }
        let Ok(page_cursor) = sage_acp_store::TurnPageCursor::new("cursor", next.as_str()) else {
            break;
        };
        let Ok(page) = runtime.load_chat_page_with_cursor(project_id, chat_id, Some(page_cursor))
        else {
            break;
        };
        if page.turns.as_slice().is_empty() {
            break;
        }
        turns.extend(page.turns.as_slice().iter().cloned());
        cursor = page.next_cursor;
        pages += 1;
    }
    (
        extract_older_turn_artifacts(&turns, repo_changes, cap),
        cursor,
    )
}

/// Loads all persisted `artifacts.db` records + annotations for `(project_id, chat_id)` off-thread.
pub(crate) fn load_db_artifacts_and_annotations(
    runtime: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
) -> Option<(Vec<ChatArtifact>, Vec<ArtifactAnnotation>)> {
    let summaries = runtime.list_chat_artifacts(project_id, chat_id).ok()?;
    let mut artifacts = Vec::with_capacity(summaries.len());
    let mut seen_ids = HashSet::with_capacity(summaries.len());
    let mut annotations: Vec<ArtifactAnnotation> = Vec::new();
    for summary in summaries {
        if !seen_ids.insert(summary.id.clone()) {
            continue;
        }
        if let Ok(record) =
            runtime.read_artifact_with_versions(project_id, chat_id, &summary.id, None)
        {
            artifacts.push(record_to_chat_artifact(&record));
            annotations.extend(record.annotations);
        }
    }
    Some((artifacts, annotations))
}

/// Extracts bounded transcript + edited-file artifacts from older SQLite turn pages (`X5`),
/// dropping raw `TurnProjection` payloads immediately so older pages stay compact in memory.
pub fn extract_older_turn_artifacts(
    turns: &[sage_acp_store::TurnProjection],
    repo_changes: &[FileChange],
    cap: usize,
) -> Vec<ChatArtifact> {
    if turns.is_empty() || cap == 0 {
        return Vec::new();
    }
    let mut out = collect_artifacts_from_turns(turns, 0);
    let mut seen: HashSet<String> = out.iter().map(|a| a.id.clone()).collect();
    push_edited_file_artifacts(turns, repo_changes, &mut seen, &mut out, cap);
    out.truncate(cap);
    out
}

impl super::AgentRightPane {
    /// The active artifact's title, language, and current (draft-edited) content.
    fn active_artifact_content(
        &self,
        cx: &gpui::Context<Self>,
    ) -> Option<(String, String, String)> {
        let (chat_id, art) = self.resolve_active_artifact(cx)?;
        let content = self
            .artifact_editor
            .draft_for(&chat_id, &art.id)
            .map(|d| d.edited.clone())
            .unwrap_or(art.markdown);
        Some((art.title, art.lang, content))
    }

    pub(super) fn copy_artifact_content(&mut self, cx: &mut gpui::Context<Self>) {
        self.artifact_editor.open_menu = None;
        if let Some((_, _, content)) = self.active_artifact_content(cx) {
            copy_and_toast(&self.state, content, "Copied artifact to clipboard.", cx);
        }
    }

    /// Saves the active artifact anywhere on disk through the native Save dialog.
    pub(super) fn export_artifact_file(
        &mut self,
        window: &gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.artifact_editor.open_menu = None;
        let Some((title, lang, content)) = self.active_artifact_content(cx) else {
            return;
        };
        let path = super::artifact_model::suggest_artifact_path_for(&title, &lang);
        let name = path.rsplit('/').next().unwrap_or("artifact.md");
        let state = self.state.clone();
        crate::mermaid::export::export_raw_bytes(
            content.into(),
            name,
            "artifact",
            state,
            window,
            cx,
        );
        cx.notify();
    }

    /// Applies any queued `PendingArtifactFocus` (from `DiagramCanvas` `Open in Artifacts`).
    pub(super) fn consume_pending_artifact_focus(
        &mut self,
        artifacts: &[ChatArtifact],
        cx: &mut gpui::Context<Self>,
    ) {
        if self.state.read(cx).pending_focus_artifact.is_none() {
            return;
        }
        if artifacts.is_empty() && self.state.read(cx).overview_artifacts.task.is_some() {
            return;
        }
        let Some(focus) = self
            .state
            .update(cx, |s, _| s.pending_focus_artifact.take())
        else {
            return;
        };
        let found = artifacts.iter().find(|art| match &focus {
            crate::state::PendingArtifactFocus::Id(id) => art.id == *id,
            crate::state::PendingArtifactFocus::DiagramSource(src) => {
                let target = src.trim();
                !target.is_empty() && art.markdown.trim() == target
            }
        });
        if let Some(art) = found {
            self.selected_artifact_id = Some(art.id.clone());
            self.artifact_explorer.open = false;
            self.artifact_editor.selected_version = None;
            self.artifact_editor.open_menu = None;
            self.artifact_editor.active_selection = None;
        }
    }
}
