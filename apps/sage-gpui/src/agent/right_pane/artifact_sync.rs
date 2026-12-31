use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, Entity, RenderImage, WeakEntity, Window};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{TurnPageCursor, TurnProjection};
use sage_core::artifacts::ArtifactAnnotation;
use sage_domain::repository::FileChange;

use crate::agent::chat_pane::selectable_md::{SelectionCapture, SelectionScope};
use crate::browser::SandboxSelection;
use crate::editor::image_tab::drop_render_image;
use crate::mermaid::export::export_raw_bytes;
use crate::mermaid::viewers::{HtmlLivePreview, HtmlRevisionUpdate, HtmlThumbKey};
use crate::runtime::BackendRuntime;
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::ui::copy_and_toast;

use super::AgentRightPane;
use super::artifact_annotations::ArtifactAnnotationsState;
use super::artifact_catalog::{push_edited_file_artifacts, record_to_chat_artifact};
use super::artifact_comments::{sandbox_marks, sandbox_marks_key};
use super::artifact_model::{
    ArtifactOrigin, suggest_artifact_path_for, workspace_file_has_preview,
};
use super::artifacts::{ChatArtifact, collect_artifacts_from_turns};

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
        let Ok(page_cursor) = TurnPageCursor::new("cursor", next.as_str()) else {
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
        if seen_ids.insert(summary.id.clone())
            && let Ok(record) =
                runtime.read_artifact_with_versions(project_id, chat_id, &summary.id, None)
        {
            artifacts.push(record_to_chat_artifact(&record));
            annotations.extend(record.annotations);
        }
    }
    Some((artifacts, annotations))
}

pub fn extract_older_turn_artifacts(
    turns: &[TurnProjection],
    repo_changes: &[FileChange],
    cap: usize,
) -> Vec<ChatArtifact> {
    if turns.is_empty() || cap == 0 {
        return Vec::new();
    }
    let mut out = collect_artifacts_from_turns(turns);
    let mut seen: HashSet<String> = out.iter().map(|a| a.id.clone()).collect();
    push_edited_file_artifacts(turns, repo_changes, &mut seen, &mut out, cap);
    out.truncate(cap);
    out
}

impl AgentRightPane {
    pub(super) fn active_artifact_content(
        &self,
        cx: &Context<Self>,
    ) -> Option<(String, String, String)> {
        let (chat_id, art) = self.resolve_active_artifact(cx)?;
        let content = self
            .artifact_editor
            .draft_for(&chat_id, &art.id)
            .map(|d| d.edited.clone())
            .unwrap_or(art.markdown);
        Some((art.title, art.lang, content))
    }

    pub(super) fn copy_artifact_content(&mut self, cx: &mut Context<Self>) {
        self.artifact_editor.open_menu = None;
        let Some((_, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let Some((_, _, content)) = self.active_artifact_content(cx) else {
            return;
        };
        if art.kind == "Image" {
            self.copy_image_artifact_bitmap(content, cx);
            return;
        }
        copy_and_toast(&self.state, content, "Copied artifact to clipboard.", cx);
    }

    pub(super) fn reference_artifact_in_chat(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn export_artifact_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.artifact_editor.open_menu = None;
        let Some((title, lang, content)) = self.active_artifact_content(cx) else {
            return;
        };
        let path = suggest_artifact_path_for(&title, &lang);
        let name = path.rsplit('/').next().unwrap_or("artifact.md");
        let state = self.state.clone();
        export_raw_bytes(content.into(), name, "artifact", state, window, cx);
        cx.notify();
    }

    pub(super) fn consume_pending_artifact_focus(
        &mut self,
        artifacts: &[ChatArtifact],
        cx: &mut Context<Self>,
    ) {
        let found = {
            let s = self.state.read(cx);
            let Some(focus) = s.pending_focus_artifact.as_ref() else {
                return;
            };
            let hit = artifacts.iter().find(|art| match focus {
                PendingArtifactFocus::All => false,
                PendingArtifactFocus::Id(id) => art.id == *id,
                PendingArtifactFocus::DiagramSource(source) => {
                    let source = source.trim();
                    !source.is_empty() && art.markdown.trim() == source
                }
            });
            let shows_all = *focus == PendingArtifactFocus::All;
            if hit.is_none() && !shows_all && s.overview_artifacts.task.is_some() {
                return;
            }
            if shows_all {
                self.artifact_explorer.reset();
                self.artifact_explorer.open = true;
            }
            hit.map(|art| {
                let editor_file = match &art.origin {
                    ArtifactOrigin::WorkspaceFile { resource, .. }
                        if !workspace_file_has_preview(art.kind) =>
                    {
                        Some(resource.clone())
                    }
                    _ => None,
                };
                (art.id.clone(), editor_file)
            })
        };
        self.state
            .update(cx, |s, _| s.pending_focus_artifact = None);
        if let Some((art_id, editor_file)) = found {
            if let Some(file) = editor_file {
                self.state
                    .update(cx, |s, cx| s.open_file_in_editor(file, cx));
                return;
            }
            self.selected_artifact_id = Some(art_id);
            self.artifact_explorer.open = false;
            self.artifact_editor.selected_version = None;
            self.artifact_editor.open_menu = None;
            self.artifact_editor.active_selection = None;
        }
    }

    pub(super) fn drop_html_live_capturing_thumb(&mut self, cx: &mut App) {
        self.media_live = None;
        self.clear_html_transient_state();
        drop_html_live_slot(&mut self.html_live, &self.state, cx);
    }

    fn on_html_live_frame_ready(&mut self, cx: &mut Context<Self>) {
        let Some((_, Ok(preview))) = self.html_live.as_mut() else {
            return;
        };
        if preview.is_surface_booting(cx) {
            return;
        }
        let dropped_placeholder = preview.clear_placeholder_thumb(cx);
        let awaiting_rev = preview.is_awaiting_revision_frame(cx);
        if !awaiting_rev {
            preview.flush_pending_update(cx);
        }
        let new_picture = !awaiting_rev
            && preview.is_surface_live(cx)
            && preview
                .latest_frame_meta(cx)
                .is_some_and(|(dark, blank)| !blank && preview.captured_theme_dark() != Some(dark));
        if new_picture && let Some(dark) = store_thumb(preview, &self.state, cx) {
            preview.set_captured_theme_dark(dark);
        }
        if dropped_placeholder || new_picture {
            cx.notify();
        }
    }

    fn on_html_placeholder_decoded(
        &mut self,
        slot_key: &HtmlSlotKey,
        img: Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        match self.html_live.as_mut() {
            Some((key, Ok(preview))) if key == slot_key => {
                if preview.accept_decoded_placeholder(img, cx) {
                    cx.notify();
                }
            }
            _ => drop_render_image(img, cx),
        }
    }

    fn on_sandbox_selection(
        &mut self,
        selection: Option<SandboxSelection>,
        cx: &mut Context<Self>,
    ) {
        self.artifact_annotations.sandbox_copy_text = None;
        self.artifact_editor.active_selection = None;
        if let Some(id) = selection
            .as_ref()
            .and_then(|s| s.clicked_mark_id.as_deref())
        {
            self.focus_artifact_annotation(id, cx);
            return;
        }
        if let Some(s) = selection.filter(|s| !s.quote.is_empty() || !s.text.is_empty()) {
            let copied = Some(s.text).filter(|text| !text.is_empty());
            let quote = Some(s.quote).filter(|quote| !quote.is_empty());
            self.artifact_editor.active_selection = Some(SelectionCapture {
                selected_text: quote.or_else(|| copied.clone()).unwrap_or_default(),
                anchor_position: s.anchor,
                scope: SelectionScope::ArtifactPane,
                source_range: None,
                occurrence: Some(s.occurrence),
                source_item_id: None,
            });
            self.artifact_annotations.sandbox_copy_text = copied;
        }
        cx.notify();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct HtmlSlotKey {
    pub chat_id: String,
    pub artifact_id: String,
}

pub(super) type HtmlLiveSlot = Option<(HtmlSlotKey, Result<HtmlLivePreview, String>)>;

fn store_thumb(
    preview: &HtmlLivePreview,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) -> Option<bool> {
    let (jpeg, width, height, is_dark) = preview.latest_frame_jpeg(cx)?;
    let key = HtmlThumbKey {
        is_dark,
        ..preview.thumb_key().clone()
    };
    state.update(cx, |s, cx| {
        s.store_html_thumb(key, jpeg, (width, height), cx)
    });
    Some(is_dark)
}

fn drop_html_live_slot(slot: &mut HtmlLiveSlot, state: &Entity<WorkbenchState>, cx: &mut App) {
    if let Some((_, Ok(mut preview))) = slot.take() {
        preview.clear_placeholder_thumb(cx);
        if !preview.is_awaiting_revision_frame(cx) {
            store_thumb(&preview, state, cx);
        }
    }
}

pub(super) struct HtmlLiveTarget<'a> {
    pub slot_key: HtmlSlotKey,
    pub source: &'a str,
    pub title: &'a str,
    pub artifact_id: &'a str,
    pub version: u64,
    pub pinned: bool,
    pub dark: bool,
    pub thumb_key: HtmlThumbKey,
}

pub(super) fn sync_html_live(
    slot: &mut HtmlLiveSlot,
    target: Option<HtmlLiveTarget<'_>>,
    annotations: &ArtifactAnnotationsState,
    state: &Entity<WorkbenchState>,
    pane: WeakEntity<AgentRightPane>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(t) = target else {
        return drop_html_live_slot(slot, state, cx);
    };
    let marks_key = sandbox_marks_key(annotations, t.artifact_id, t.version, t.pinned);
    let marks = || sandbox_marks(annotations, t.artifact_id, t.version, t.pinned);
    if let Some((_, live)) = slot.as_mut().filter(|(key, _)| *key == t.slot_key) {
        match live {
            Ok(preview) => {
                if !preview.is_surface_booting(cx) {
                    preview.clear_placeholder_thumb(cx);
                }
                let need_marks = preview.marks_key() != marks_key
                    || preview.thumb_key().content_hash != t.thumb_key.content_hash;
                let update = HtmlRevisionUpdate {
                    source: t.source,
                    version: t.version,
                    title: t.title,
                    dark: t.dark,
                    thumb_key: t.thumb_key.clone(),
                    marks: if need_marks { marks() } else { Vec::new() },
                    marks_key,
                };
                if let Err(err) = preview.update_content(update, cx) {
                    *live = Err(err);
                }
            }
            Err(_) => {
                drop_html_live_slot(slot, state, cx);
            }
        }
        if slot.is_some() {
            return;
        }
    }
    drop_html_live_slot(slot, state, cx);
    let (selected_in, bridged_in, painted_in) = (pane.clone(), pane.clone(), pane.clone());
    let slot_key = t.slot_key.clone();
    let bridge_owner = t.slot_key.clone();
    let placeholder_key = t.slot_key;
    let bridge_title = t.title.to_owned();
    let live = HtmlLivePreview::start(
        t.source,
        marks(),
        marks_key,
        t.thumb_key,
        state.clone(),
        Rc::new(move |selection, cx| {
            let _ = selected_in.update(cx, |pane, cx| pane.on_sandbox_selection(selection, cx));
        }),
        Rc::new(move |event, cx| {
            let (owner, title) = (bridge_owner.clone(), bridge_title.clone());
            let _ = bridged_in.update(cx, |pane, cx| {
                pane.on_sandbox_bridge_event(event, owner, title, cx)
            });
        }),
        move |cx| {
            let _ = painted_in.update(cx, |pane, cx| pane.on_html_live_frame_ready(cx));
        },
        move |img, cx| {
            if let Some(pane) = pane.upgrade() {
                pane.update(cx, |pane, cx| {
                    pane.on_html_placeholder_decoded(&placeholder_key, img, cx);
                });
            } else {
                drop_render_image(img, cx);
            }
        },
        window,
        cx,
    );
    *slot = Some((slot_key, live));
}
