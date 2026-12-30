use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, AppContext as _, Bounds, Context, Entity, Pixels, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_core::artifacts::{
    ArtifactAnnotation, CreateAnnotationInput, StructuredArtifactAnchor, format_node_anchor,
    parse_structured_anchor,
};
use sage_core::time::now_millis;

use crate::agent::chat_pane::add_citation;
use crate::agent::chat_pane::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationStore, SelectionSource,
    TextSelectionAnchor, pane_size, point_in_pane, render_selection_popover,
};
use crate::agent::chat_pane::selectable_md::{
    ActiveSelectionScope, AnnotationMark, SelectionCapture, SelectionScope,
    format_selection_anchor, occurrence_from_anchor,
};
use crate::mermaid::{AnnotatedDiagramNode, DiagramNodeAnnotate, DiagramNodeHooks};
use crate::state::{CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_db_ops::{AnnotationDbOp, AnnotationDbTask};
use super::artifacts::ChatArtifact;
use crate::ui::{copy_and_toast, toast};

pub(super) struct ArtifactAnnotationsState {
    pub(super) store: AnnotationStore,
    pub(super) composers: HashMap<String, Entity<AnnotationComposerView>>,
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
        self.composers.clear();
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

    pub(super) fn stop_hidden_dictation(&self, shown: Option<&str>, cx: &mut App) {
        for (artifact, composer) in &self.composers {
            if Some(artifact.as_str()) != shown {
                composer.update(cx, AnnotationComposerView::stop_dictation);
            }
        }
    }

    pub(super) fn open_count_for(&self, artifact_id: &str) -> usize {
        self.store.open_count_for(artifact_id)
    }

    pub(super) fn pending_mark_for(&self, artifact_id: &str, cx: &App) -> Option<AnnotationMark> {
        let anchor = self.composers.get(artifact_id)?.read(cx).anchor();
        let occurrence = occurrence_from_anchor(&anchor.anchor_label);
        (!anchor.quote.trim().is_empty())
            .then(|| AnnotationMark::pending(anchor.quote.clone(), occurrence))
    }
}

impl AgentRightPane {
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
        self.pin_active_artifact(cx);
        self.clear_artifact_selection(cx);
        self.artifact_editor.open_menu = None;

        let (anchor_x, anchor_y) = self.artifact_annotations.popover_position(&capture);
        let chat_id = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| "draft".to_owned());
        let occurrence = capture.occurrence.unwrap_or(0);
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote: capture.selected_text,
            anchor_label: format_selection_anchor(active_version, occurrence),
            anchor_x,
            anchor_y,
        };
        let voice_target_id = format!("artifact-{chat_id}-{}", art.id);
        let (from_db, saving, state) = (art.from_db, cx.entity().downgrade(), self.state.clone());
        let (closing, closed) = (saving.clone(), art.id.clone());
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |anchor, comment, _, cx| {
                let version = active_version;
                saving
                    .update(cx, |pane, cx| {
                        pane.save_artifact_comment(anchor, comment, version, from_db, cx)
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
        let composers = &mut self.artifact_annotations.composers;
        composers.retain(|_, hidden| !hidden.read(cx).draft_text(cx).trim().is_empty());
        composers.insert(art.id.clone(), composer);
        cx.notify();
    }

    fn save_artifact_comment(
        &mut self,
        anchor: TextSelectionAnchor,
        comment: String,
        version: u32,
        from_db: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_enqueue_annotation_db_op(from_db, cx) {
            return false;
        }
        let (project_id, chat_id) = self
            .active_db_context(cx)
            .map(|(project, chat, _)| (project, chat))
            .unwrap_or_default();
        let note = CreateAnnotationInput {
            id: String::new(),
            project_id,
            chat_id,
            artifact_id: anchor.target_id,
            version: Some(i64::from(version.max(1))),
            quote: anchor.quote,
            anchor: anchor.anchor_label,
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
        self.artifact_annotations
            .composers
            .remove(&note.artifact_id);
        if from_db {
            self.enqueue_annotation_db_op(note.artifact_id.clone(), AnnotationDbOp::Add(note), cx);
        }
        cx.notify();
        true
    }

    pub(super) fn diagram_node_hooks(
        &self,
        sel: &ChatArtifact,
        active_version: u32,
        cx: &Context<Self>,
    ) -> DiagramNodeHooks {
        let annotated: Vec<AnnotatedDiagramNode> = self
            .artifact_annotations
            .store
            .open_notes_for(&sel.id)
            .into_iter()
            .filter_map(|note| match parse_structured_anchor(&note.anchor) {
                Some(StructuredArtifactAnchor::Node { node_id }) => Some(AnnotatedDiagramNode {
                    id: note.id,
                    node_id,
                    comment: note.comment,
                }),
                _ => None,
            })
            .collect();
        let (ent_add, ent_focus, art) = (
            cx.entity().downgrade(),
            cx.entity().downgrade(),
            sel.clone(),
        );
        DiagramNodeHooks {
            annotated: Arc::new(annotated),
            on_annotate: Rc::new(move |hit, window, cx| {
                let _ = ent_add.update(cx, |pane, cx| {
                    pane.open_diagram_node_comment(hit, &art, active_version, window, cx);
                });
            }),
            on_focus: Rc::new(move |id, _, cx| {
                let _ = ent_focus.update(cx, |pane, cx| pane.focus_artifact_annotation(&id, cx));
            }),
        }
    }

    pub(super) fn open_diagram_node_comment(
        &mut self,
        hit: DiagramNodeAnnotate,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pin_active_artifact(cx);
        self.clear_artifact_selection(cx);
        self.artifact_editor.open_menu = None;
        let (anchor_x, anchor_y) =
            point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let chat_id = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| "draft".to_owned());
        let quote = if hit.label.trim().is_empty() {
            hit.node_id.clone()
        } else {
            hit.label
        };
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote,
            anchor_label: format_node_anchor(&hit.node_id),
            anchor_x,
            anchor_y,
        };
        let voice_target_id = format!("artifact-{chat_id}-{}", art.id);
        let (from_db, saving, state) = (art.from_db, cx.entity().downgrade(), self.state.clone());
        let (closing, closed) = (saving.clone(), art.id.clone());
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |anchor, comment, _, cx| {
                saving
                    .update(cx, |pane, cx| {
                        pane.save_artifact_comment(anchor, comment, active_version, from_db, cx)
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
        let composers = &mut self.artifact_annotations.composers;
        composers.retain(|_, hidden| !hidden.read(cx).draft_text(cx).trim().is_empty());
        composers.insert(art.id.clone(), composer);
        cx.notify();
    }
}
