use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use gpui::{AnyElement, App, AppContext as _, Bounds, Context, Entity, Pixels, Task, Window};
use gpui_component::input::InputState;
use sage_core::artifacts::{
    ArtifactAnnotation, CreateAnnotationInput, format_node_anchor, parse_structured_anchor,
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
use crate::mermaid::DiagramNodeAnnotate;
use crate::state::{CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_db_ops::{AnnotationDbOp, AnnotationDbTask};
use super::artifacts::ChatArtifact;
use crate::ui::{copy_and_toast, toast};

const MAX_COMMENT_BOXES: usize = 16;
const COMMENT_BOX_CAP_ERR: &str = "Too many unsaved comments (max 16). Save or discard one first.";

pub(super) type ComposerSlot = (String, String);
pub(super) type ComposerKey = (String, String, String);

pub(super) struct ArtifactAnnotationsState {
    pub(super) store: AnnotationStore,
    pub(super) composers: HashMap<ComposerKey, Entity<AnnotationComposerView>>,
    pub(super) active_composer: HashMap<ComposerSlot, String>,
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
            active_composer: HashMap::new(),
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

    pub(super) fn active_composer_for(
        &self,
        chat_id: &str,
        artifact_id: &str,
    ) -> Option<&Entity<AnnotationComposerView>> {
        let slot = (chat_id.to_owned(), artifact_id.to_owned());
        if let Some(place) = self.active_composer.get(&slot)
            && let Some(c) = self
                .composers
                .get(&(slot.0.clone(), slot.1.clone(), place.clone()))
        {
            return Some(c);
        }
        self.composers
            .iter()
            .find(|((c, a, _), _)| c == chat_id && a == artifact_id)
            .map(|(_, composer)| composer)
    }

    pub(super) fn drop_unused_composers(&mut self, cx: &App) {
        self.composers
            .retain(|_, composer| !composer.read(cx).draft_text(cx).trim().is_empty());
        self.active_composer.retain(|(chat, art), place| {
            self.composers
                .contains_key(&(chat.clone(), art.clone(), place.clone()))
        });
    }

    pub(super) fn remove_composer(&mut self, key: &ComposerKey) {
        self.composers.remove(key);
        let slot = (key.0.clone(), key.1.clone());
        if self.active_composer.get(&slot) != Some(&key.2) {
            return;
        }
        let next = self
            .composers
            .keys()
            .find(|(c, a, _)| c == &key.0 && a == &key.1)
            .map(|(_, _, place)| place.clone());
        if let Some(place) = next {
            self.active_composer.insert(slot, place);
        } else {
            self.active_composer.remove(&slot);
        }
    }

    pub(super) fn stop_hidden_dictation(&self, shown: Option<(&str, &str)>, cx: &mut App) {
        let active_key = shown.and_then(|(chat, art)| {
            let slot = (chat.to_owned(), art.to_owned());
            self.active_composer
                .get(&slot)
                .map(|place| (slot.0, slot.1, place.clone()))
        });
        for (key, composer) in &self.composers {
            if active_key.as_ref() != Some(key) {
                composer.update(cx, AnnotationComposerView::stop_dictation);
            }
        }
    }

    pub(super) fn open_count_for(&self, artifact_id: &str) -> usize {
        self.store.open_count_for(artifact_id)
    }

    pub(super) fn pending_mark_for(
        &self,
        chat_id: &str,
        artifact_id: &str,
        cx: &App,
    ) -> Option<AnnotationMark> {
        let anchor = self
            .active_composer_for(chat_id, artifact_id)?
            .read(cx)
            .anchor();
        if parse_structured_anchor(&anchor.anchor_label).is_some() {
            return None;
        }
        let occurrence = occurrence_from_anchor(&anchor.anchor_label);
        (!anchor.quote.trim().is_empty())
            .then(|| AnnotationMark::pending(anchor.quote.clone(), occurrence))
    }
}

impl AgentRightPane {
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
        let pos = self.artifact_annotations.popover_position(&capture);
        let occurrence = capture.occurrence.unwrap_or(0);
        let anchor_label = format_selection_anchor(active_version, occurrence);
        let place_key = format!("{anchor_label}\0{}", capture.selected_text);
        self.open_comment_composer(
            art,
            active_version,
            capture.selected_text,
            anchor_label,
            place_key,
            pos,
            window,
            cx,
        );
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared composer opener handles both text selection and diagram node annotations"
    )]
    fn open_comment_composer(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        quote: String,
        anchor_label: String,
        place_key: String,
        (anchor_x, anchor_y): (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat_id = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_default();
        let slot = (chat_id.clone(), art.id.clone());
        let key = (chat_id.clone(), art.id.clone(), place_key.clone());
        let prepare = |pane: &mut Self, cx: &mut Context<Self>| {
            pane.pin_active_artifact(cx);
            pane.clear_artifact_selection(cx);
            pane.artifact_editor.open_menu = None;
        };
        if let Some(existing) = self.artifact_annotations.composers.get(&key).cloned() {
            prepare(self, cx);
            self.artifact_annotations
                .active_composer
                .insert(slot, place_key);
            existing.update(cx, |c, cx| c.focus_input(window, cx));
            return cx.notify();
        }
        self.artifact_annotations.drop_unused_composers(cx);
        if self.artifact_annotations.composers.len() >= MAX_COMMENT_BOXES {
            return toast(&self.state, COMMENT_BOX_CAP_ERR, true, cx);
        }
        prepare(self, cx);

        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote,
            anchor_label,
            anchor_x,
            anchor_y,
        };
        let voice_target_id = format!("artifact-{chat_id}-{}", art.id);
        let (from_db, saving, state) = (art.from_db, cx.entity().downgrade(), self.state.clone());
        let (closing, save_key, cancel_key) = (saving.clone(), key.clone(), key.clone());
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |anchor, comment, _, cx| {
                let key = save_key.clone();
                saving
                    .update(cx, |pane, cx| {
                        pane.save_artifact_comment(
                            anchor,
                            comment,
                            active_version,
                            from_db,
                            key,
                            cx,
                        )
                    })
                    .unwrap_or(false)
            }),
            on_cancel: Rc::new(move |_, cx| {
                let key = cancel_key.clone();
                let _ = closing.update(cx, |pane, cx| {
                    pane.artifact_annotations.remove_composer(&key);
                    cx.notify();
                });
            }),
            on_delete: None,
        };
        let composer = cx.new(|cx| {
            AnnotationComposerView::new(state, voice_target_id, anchor, None, callbacks, window, cx)
        });
        self.artifact_annotations.composers.insert(key, composer);
        self.artifact_annotations
            .active_composer
            .insert(slot, place_key);
        cx.notify();
    }

    fn save_artifact_comment(
        &mut self,
        anchor: TextSelectionAnchor,
        comment: String,
        version: u32,
        from_db: bool,
        key: ComposerKey,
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
        self.artifact_annotations.remove_composer(&key);
        if from_db {
            self.enqueue_annotation_db_op(note.artifact_id.clone(), AnnotationDbOp::Add(note), cx);
        }
        cx.notify();
        true
    }

    pub(super) fn open_diagram_node_comment(
        &mut self,
        hit: DiagramNodeAnnotate,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let quote = if hit.label.trim().is_empty() {
            hit.node_id.clone()
        } else {
            hit.label
        };
        let anchor_label = format_node_anchor(&hit.node_id);
        self.open_comment_composer(
            art,
            active_version,
            quote,
            anchor_label.clone(),
            anchor_label,
            pos,
            window,
            cx,
        );
    }
}
