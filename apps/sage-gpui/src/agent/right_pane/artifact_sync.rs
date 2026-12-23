//! Shared background DB-artifact & older-page artifact loaders (`R5`, `X5`, `X8`) invoked by
//! `WorkbenchState` (`state/async_refresh.rs`).

use std::collections::HashSet;
use std::rc::Rc;

use sage_acp_protocol::intent::PageCursor;
use sage_core::artifacts::ArtifactAnnotation;
use sage_domain::repository::FileChange;

use crate::agent::chat_pane::selectable_md::{SelectionCapture, SelectionScope};
use crate::browser::SandboxSelectionHandler;
use crate::mermaid::viewers::{HtmlLivePreview, HtmlThumbKey};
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

    pub(super) fn reference_artifact_in_chat(&mut self, cx: &mut gpui::Context<Self>) {
        self.artifact_editor.open_menu = None;
        let Some((chat_id, artifact)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let Some((title, _, content)) = self.active_artifact_content(cx) else {
            return;
        };
        self.state.update(cx, |s, cx| {
            let key = format!("art-reference:{}", artifact.id);
            s.upsert_deduped_context_chip(&chat_id, key, title, content, Vec::new(), cx);
            s.request_composer_focus();
            cx.notify();
        });
        cx.notify();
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

    /// Applies any queued `PendingArtifactFocus` (from inline Artifact cards or `DiagramCanvas`).
    pub(super) fn consume_pending_artifact_focus(
        &mut self,
        artifacts: &[ChatArtifact],
        cx: &mut gpui::Context<Self>,
    ) {
        let found_id = {
            let s = self.state.read(cx);
            let Some(focus) = s.pending_focus_artifact.as_ref() else {
                return;
            };
            let hit = artifacts.iter().find(|art| match focus {
                crate::state::PendingArtifactFocus::Id(id) => art.id == *id,
                crate::state::PendingArtifactFocus::DiagramSource(src) => {
                    let target = src.trim();
                    !target.is_empty() && art.markdown.trim() == target
                }
            });
            if hit.is_none() && s.overview_artifacts.task.is_some() {
                return;
            }
            hit.map(|art| art.id.clone())
        };
        let _ = self
            .state
            .update(cx, |s, _| s.pending_focus_artifact.take());
        if let Some(art_id) = found_id {
            self.selected_artifact_id = Some(art_id);
            self.artifact_explorer.open = false;
            self.artifact_editor.selected_version = None;
            self.artifact_editor.open_menu = None;
            self.artifact_editor.active_selection = None;
        }
    }

    /// Captures the latest live sandbox JPEG into `WorkbenchState::html_thumb_cache` before
    /// dropping `self.html_live` (tearing down loopback server + Chromium so idle RAM stays 0).
    pub(super) fn drop_html_live_capturing_thumb(&mut self, cx: &mut gpui::App) {
        drop_html_live_slot(&mut self.html_live, &self.state, cx);
    }

    /// Invoked when the live HTML sandbox leaves `BlankPage` (frame 1, Error, or Idle): clears the
    /// boot placeholder once, caches the first non-blank frame per theme, and stays a zero-alloc
    /// no-op on subsequent scroll/hover/screencast updates (`A1`, `A6`).
    pub(super) fn on_html_live_frame_ready(&mut self, cx: &mut gpui::Context<Self>) {
        let Some((_, Ok(preview))) = self.html_live.as_mut() else {
            return;
        };
        if preview.is_surface_booting(cx) {
            return;
        }
        let dropped_placeholder = preview.clear_placeholder_thumb(cx);
        if !preview.is_surface_live(cx) {
            if dropped_placeholder {
                cx.notify();
            }
            return;
        }
        let Some((frame_dark, is_blank_frame)) = preview.latest_frame_meta(cx) else {
            if dropped_placeholder {
                cx.notify();
            }
            return;
        };
        if preview.captured_theme_dark() == Some(frame_dark) || is_blank_frame {
            if dropped_placeholder {
                cx.notify();
            }
            return;
        }
        if let Some((jpeg, w, h, dark)) = preview.latest_frame_jpeg(cx) {
            let mut key = preview.thumb_key().clone();
            key.is_dark = dark;
            preview.set_captured_theme_dark(dark);
            self.state
                .update(cx, |s, cx| s.store_html_thumb(key, jpeg, (w, h), cx));
        }
        cx.notify();
    }

    pub(super) fn on_html_placeholder_decoded(
        &mut self,
        slot_key: u64,
        img: std::sync::Arc<gpui::RenderImage>,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some((k, Ok(preview))) = self.html_live.as_mut()
            && *k == slot_key
        {
            if preview.accept_decoded_placeholder(img, cx) {
                cx.notify();
            }
        } else {
            crate::editor::image_tab::drop_render_image(img, cx);
        }
    }
}

pub(super) type HtmlLiveSlot = Option<(u64, Result<HtmlLivePreview, String>)>;

pub(super) fn drop_html_live_slot(
    slot: &mut HtmlLiveSlot,
    state: &gpui::Entity<crate::state::WorkbenchState>,
    cx: &mut gpui::App,
) {
    let Some((_, Ok(mut preview))) = slot.take() else {
        return;
    };
    preview.clear_placeholder_thumb(cx);
    if let Some((jpeg, w, h, frame_dark)) = preview.latest_frame_jpeg(cx) {
        let mut key = preview.thumb_key().clone();
        key.is_dark = frame_dark;
        state.update(cx, |s, cx| s.store_html_thumb(key, jpeg, (w, h), cx));
    }
}

pub(super) struct HtmlLiveTarget<'a> {
    pub slot_key: u64,
    pub source: &'a str,
    pub artifact_id: &'a str,
    pub active_version: u32,
    pub pinned_version: bool,
    pub marks_key: u64,
    pub thumb_key: HtmlThumbKey,
}

pub(super) fn sync_html_live(
    slot: &mut HtmlLiveSlot,
    target: Option<HtmlLiveTarget<'_>>,
    annotations: &super::artifact_annotations::ArtifactAnnotationsState,
    state: &gpui::Entity<crate::state::WorkbenchState>,
    pane: gpui::WeakEntity<super::AgentRightPane>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    match target {
        None => drop_html_live_slot(slot, state, cx),
        Some(t) if slot.as_ref().is_some_and(|(k, _)| *k == t.slot_key) => {
            if let Some((_, Ok(preview))) = slot.as_mut() {
                if !preview.is_surface_booting(cx) {
                    preview.clear_placeholder_thumb(cx);
                }
                if preview.marks_key() != t.marks_key {
                    let marks = super::AgentRightPane::sandbox_marks(
                        annotations,
                        t.artifact_id,
                        t.active_version,
                        t.pinned_version,
                    );
                    preview.sync_marks(marks, t.marks_key, cx);
                }
            }
        }
        Some(t) => {
            drop_html_live_slot(slot, state, cx);
            let marks = if t.marks_key == 0 {
                Vec::new()
            } else {
                super::AgentRightPane::sandbox_marks(
                    annotations,
                    t.artifact_id,
                    t.active_version,
                    t.pinned_version,
                )
            };
            let sel_pane = pane.clone();
            let frame_pane = pane.clone();
            let ph_pane = pane;
            let slot_key = t.slot_key;
            let on_selection: SandboxSelectionHandler = Rc::new(move |sel, cx| {
                let _ = sel_pane.update(cx, |pane, cx| {
                    pane.artifact_annotations.sandbox_copy_text = None;
                    if let Some(id) = sel.as_ref().and_then(|s| s.clicked_mark_id.as_deref()) {
                        pane.artifact_editor.active_selection = None;
                        pane.focus_artifact_annotation(id, cx);
                        return;
                    }
                    pane.artifact_editor.active_selection = sel
                        .filter(|s| !s.quote.is_empty() || !s.text.is_empty())
                        .map(|s| {
                            let selected_text = if s.quote.is_empty() {
                                s.text.clone()
                            } else {
                                s.quote
                            };
                            pane.artifact_annotations.sandbox_copy_text =
                                (!s.text.is_empty()).then_some(s.text);
                            SelectionCapture {
                                selected_text,
                                anchor_position: s.anchor,
                                scope: SelectionScope::ArtifactPane,
                                source_range: None,
                                occurrence: Some(s.occurrence),
                                source_item_id: None,
                            }
                        });
                    cx.notify();
                });
            });
            let on_live_frame = move |cx: &mut gpui::App| {
                let _ = frame_pane.update(cx, |pane, cx| pane.on_html_live_frame_ready(cx));
            };
            let on_placeholder = move |img: std::sync::Arc<gpui::RenderImage>,
                                       cx: &mut gpui::App| {
                if ph_pane
                    .update(cx, |pane, cx| {
                        pane.on_html_placeholder_decoded(slot_key, img.clone(), cx);
                    })
                    .is_err()
                {
                    crate::editor::image_tab::drop_render_image(img, cx);
                }
            };
            *slot = Some((
                t.slot_key,
                HtmlLivePreview::start(
                    t.source,
                    marks,
                    t.marks_key,
                    t.thumb_key,
                    state.clone(),
                    on_selection,
                    on_live_frame,
                    on_placeholder,
                    window,
                    cx,
                ),
            ));
        }
    }
}
