use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, Pixels, Point, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};
use sage_core::artifacts::{ArtifactAnnotation, CreateAnnotationInput, SpatialAnchor};
use sage_core::time::now_millis;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::chat_pane::add_citation;
use crate::agent::chat_pane::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationStore, SelectionSource,
    TextSelectionAnchor, pane_size, point_in_pane, render_selection_popover,
};
use crate::agent::chat_pane::selectable_md::{
    ActiveSelectionScope, AnnotationMark, SelectionCapture, SelectionScope,
    format_selection_anchor, occurrence_from_anchor,
};
use crate::state::{CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, RightPaneLens};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_db_ops::{AnnotationDbOp, AnnotationDbTask};
use super::artifact_editor::DraftKey;
use super::artifacts::ChatArtifact;
use crate::ui::{copy_and_toast, toast};

const MAX_COMMENT_BOXES: usize = 16;
const COMMENT_BOX_CAP_ERR: &str = "Too many unsaved comments (max 16). Save or discard one first.";

pub(super) struct ArtifactAnnotationsState {
    pub(super) store: AnnotationStore,
    pub(super) composers: HashMap<DraftKey, Entity<AnnotationComposerView>>,
    pub(super) editing_id: Option<String>,
    pub(super) edit_input: Entity<InputState>,
    pub(super) show_resolved: bool,
    pub(super) preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) persist_queue: VecDeque<AnnotationDbTask>,
    pub(super) persist_task: Option<Task<()>>,
    pub(super) deferred_db_sync: bool,
    pub(super) focused_id: Option<String>,
    pub(super) focus_nonce: usize,
    pub(super) sandbox_copy_text: Option<String>,
}

impl ArtifactAnnotationsState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Update annotation comment…"));
        Self {
            store: AnnotationStore::default(),
            composers: HashMap::new(),
            editing_id: None,
            edit_input,
            show_resolved: false,
            preview_bounds: Rc::new(Cell::new(Bounds::default())),
            persist_queue: VecDeque::new(),
            persist_task: None,
            deferred_db_sync: false,
            focused_id: None,
            focus_nonce: 0,
            sandbox_copy_text: None,
        }
    }

    pub(super) fn has_pending_db_ops(&self) -> bool {
        self.persist_task.is_some() || !self.persist_queue.is_empty()
    }

    pub(super) fn sync_from_db(&mut self, notes: &[ArtifactAnnotation]) {
        self.store = AnnotationStore::from_saved(notes);
    }

    pub(super) fn reset_for_chat_switch(&mut self) {
        self.store = AnnotationStore::default();
        self.editing_id = None;
        self.show_resolved = false;
        self.deferred_db_sync = false;
        self.focused_id = None;
        self.sandbox_copy_text = None;
    }

    pub(super) fn preview_size(&self) -> (f32, f32) {
        pane_size(self.preview_bounds.get())
    }

    fn popover_position(&self, capture: &SelectionCapture) -> (f32, f32) {
        point_in_pane(capture.anchor_position, self.preview_bounds.get())
    }

    pub(super) fn stop_dictation_except(&self, shown: Option<&DraftKey>, cx: &mut App) {
        for (key, composer) in &self.composers {
            if Some(key) != shown {
                composer.update(cx, AnnotationComposerView::stop_dictation);
            }
        }
    }

    pub(super) fn forget_chat(&mut self, chat_id: &str) {
        self.composers.retain(|(chat, _), _| chat != chat_id);
    }

    pub(super) fn drop_unused_composers(&mut self, cx: &App) {
        self.composers.retain(|_, it| !it.read(cx).is_unused(cx));
    }

    pub(super) fn open_count_for(&self, artifact_id: &str) -> usize {
        self.store.open_count_for(artifact_id)
    }
}

impl AgentRightPane {
    fn comment_box_key(&self, artifact_id: &str, cx: &App) -> DraftKey {
        let chat = self.state.read(cx).active_chat_id.clone();
        (chat.unwrap_or_default(), artifact_id.to_owned())
    }

    pub(super) fn comment_box(
        &self,
        artifact_id: &str,
        cx: &App,
    ) -> Option<&Entity<AnnotationComposerView>> {
        let key = self.comment_box_key(artifact_id, cx);
        self.artifact_annotations.composers.get(&key)
    }

    pub(super) fn pending_comment_mark(
        &self,
        artifact_id: &str,
        cx: &App,
    ) -> Option<AnnotationMark> {
        let anchor = self.comment_box(artifact_id, cx)?.read(cx).anchor();
        let occurrence = occurrence_from_anchor(&anchor.anchor_label);
        (!anchor.quote.trim().is_empty())
            .then(|| AnnotationMark::pending(anchor.quote.clone(), occurrence))
    }

    pub(super) fn stop_hidden_dictation(&self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        if s.annotation_voice.active_target_id.is_none() {
            return;
        }
        let in_view = s.window_mode == WorkbenchWindowMode::Agent
            && s.right_pane_open
            && s.right_pane_lens == RightPaneLens::Artifacts
            && !self.artifact_explorer.open;
        let shown = in_view.then(|| self.resolve_active_artifact(cx)).flatten();
        let shown = shown.map(|(chat, art)| (chat, art.id));
        self.artifact_annotations
            .stop_dictation_except(shown.as_ref(), cx);
    }

    pub(super) fn subscribe_annotation_edit_input(
        edit_input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Subscription {
        cx.subscribe_in(edit_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. })
                && let Some(id) = this.artifact_annotations.editing_id.clone()
            {
                this.save_edit_artifact_annotation(id, cx);
            }
        })
    }

    pub(super) fn render_artifact_selection_popover(
        &self,
        capture: &SelectionCapture,
        sel: &ChatArtifact,
        active_version: u32,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let notes = &self.artifact_annotations;
        let (commented, artifact) = (capture.clone(), sel.clone());
        let quoted = notes.sandbox_copy_text.as_ref();
        let quoted = quoted.unwrap_or(&capture.selected_text).clone();
        let citation = ComposerCitationMeta {
            source: CitationSource::Artifact,
            quote: quoted.clone(),
            comment: None,
            source_label: Some(sel.title.clone()),
            message_id: None,
            artifact_id: Some(sel.id.clone()),
            occurrence: 0,
            anchor_pos: None,
            anchor_scroll_y: None,
        };
        render_selection_popover(
            "rp-art",
            notes.popover_position(capture),
            notes.preview_size(),
            p,
            cx.listener(move |pane, _, window, cx| {
                let capture = commented.clone();
                pane.open_artifact_comment(capture, &artifact, active_version, window, cx);
            }),
            cx.listener(move |pane, _, _, cx| {
                pane.clear_artifact_selection(cx);
                let chat = pane.state.read(cx).active_chat_id.clone();
                let chat = chat.unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
                add_citation(&pane.state, &chat, citation.clone(), cx);
                cx.notify();
            }),
            cx.listener(move |pane, _, _, cx| {
                pane.clear_artifact_selection(cx);
                pane.artifact_editor.open_menu = None;
                copy_and_toast(&pane.state, quoted.clone(), "Copied selection.", cx);
                cx.notify();
            }),
        )
    }

    fn clear_artifact_selection(&mut self, cx: &mut App) {
        self.artifact_editor.active_selection = None;
        self.artifact_annotations.sandbox_copy_text = None;
        ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
    }

    pub(super) fn open_artifact_comment(
        &mut self,
        capture: SelectionCapture,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (anchor_x, anchor_y) = self.artifact_annotations.popover_position(&capture);
        let occurrence = capture.occurrence.unwrap_or(0);
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote: capture.selected_text,
            anchor_label: format_selection_anchor(active_version, occurrence),
            anchor_x,
            anchor_y,
        };
        self.open_comment_composer(art, active_version, anchor, None, window, cx);
    }

    pub(super) fn open_canvas_pin_comment(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        pin: (String, String),
        screen_point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (anchor_label, quote) = pin;
        let key = self.comment_box_key(&art.id, cx);
        if self.artifact_annotations.composers.contains_key(&key) {
            toast(
                &self.state,
                "Save or cancel the open comment before pinning another spot.",
                false,
                cx,
            );
            return;
        }
        let bounds = self.artifact_annotations.preview_bounds.get();
        let (anchor_x, anchor_y) = point_in_pane(screen_point, bounds);
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote,
            anchor_label,
            anchor_x,
            anchor_y,
        };
        self.open_comment_composer(art, active_version, anchor, None, window, cx);
    }

    pub(super) fn open_spatial_artifact_comment(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        spatial: SpatialAnchor,
        screen_point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (anchor_x, anchor_y) =
            point_in_pane(screen_point, self.artifact_annotations.preview_bounds.get());
        let label = spatial.format_label();
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote: format!("Image {} {label}", spatial.kind_str()),
            anchor_label: format!("v{} · {label}", active_version.max(1)),
            anchor_x,
            anchor_y,
        };
        let spatial_meta = spatial
            .to_json_string()
            .ok()
            .map(|json| (spatial.kind_str().to_owned(), json));
        self.open_comment_composer(art, active_version, anchor, spatial_meta, window, cx);
    }

    fn open_comment_composer(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        anchor: TextSelectionAnchor,
        spatial_meta: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let notes = &mut self.artifact_annotations;
        notes.drop_unused_composers(cx);
        let key = self.comment_box_key(&art.id, cx);
        if self.artifact_annotations.composers.contains_key(&key) {
            return;
        }
        if self.artifact_annotations.composers.len() >= MAX_COMMENT_BOXES {
            toast(&self.state, COMMENT_BOX_CAP_ERR, true, cx);
            return;
        }
        self.pin_active_artifact(cx);
        self.clear_artifact_selection(cx);
        self.artifact_editor.open_menu = None;
        let voice_target_id = format!("artifact-{}-{}", key.0, key.1);
        let (from_db, saving, state) = (art.from_db, cx.entity().downgrade(), self.state.clone());
        let (closing, closed) = (saving.clone(), key.clone());
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |anchor, comment, _, cx| {
                let meta = spatial_meta.clone();
                saving
                    .update(cx, |pane, cx| {
                        pane.save_artifact_comment_with_meta(
                            anchor,
                            comment,
                            active_version,
                            from_db,
                            meta,
                            cx,
                        )
                    })
                    .unwrap_or(false)
            }),
            on_cancel: Rc::new(move |_, cx| {
                let _ = closing.update(cx, |pane, cx| {
                    pane.artifact_annotations.composers.remove(&closed);
                    cx.notify();
                });
            }),
            on_delete: None,
        };
        let composer = cx.new(|cx| {
            AnnotationComposerView::new(state, voice_target_id, anchor, None, callbacks, window, cx)
        });
        self.artifact_annotations.composers.insert(key, composer);
        cx.notify();
    }

    fn save_artifact_comment_with_meta(
        &mut self,
        anchor: TextSelectionAnchor,
        comment: String,
        version: u32,
        from_db: bool,
        spatial_meta: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_enqueue_annotation_db_op(from_db, cx) {
            return false;
        }
        let (project_id, chat_id) = self
            .active_db_context(cx)
            .map(|(project, chat, _)| (project, chat))
            .unwrap_or_default();
        let (anchor_kind, anchor_json) = match spatial_meta {
            Some((k, j)) => (Some(k), Some(j)),
            None => (None, None),
        };
        let note = CreateAnnotationInput {
            id: String::new(),
            project_id,
            chat_id,
            artifact_id: anchor.target_id,
            version: Some(i64::from(version.max(1))),
            quote: anchor.quote,
            anchor: anchor.anchor_label,
            anchor_kind,
            anchor_json,
            comment,
            now_ms: now_millis(),
        };
        let note = match self.artifact_annotations.store.add(note) {
            Ok(note) => note,
            Err(msg) => {
                toast(&self.state, msg, true, cx);
                return false;
            }
        };
        let key = self.comment_box_key(&note.artifact_id, cx);
        self.artifact_annotations.composers.remove(&key);
        if from_db {
            self.enqueue_annotation_db_op(note.artifact_id.clone(), AnnotationDbOp::Add(note), cx);
        }
        cx.notify();
        true
    }
}
