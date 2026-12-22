//! Highlight-to-Annotate popover and voice-enabled `AnnotationComposerView` wired cleanly to
//! `AnnotationStore` + off-thread `artifacts.db` persistence for `AgentRightPane`. The Comments
//! drawer and inline highlight marks live in `artifact_comments`.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, Pixels, Task, WeakEntity, Window,
};
use gpui_component::input::{InputEvent, InputState};
use sage_core::artifacts::{ArtifactAnnotation, CreateAnnotationInput};
use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationItem, AnnotationStore,
    NewAnnotation, SelectionPopoverCallbacks, SelectionSource, TextSelectionAnchor,
    render_selection_popover, stage_citation_chip_in_composer,
};
use crate::agent::chat_pane::selectable_md::{
    ActiveSelectionScope, SelectionCapture, SelectionScope, format_selection_anchor,
    link_annotation_marks, occurrence_index_for_range,
};
use crate::state::{CitationSource, ComposerCitationMeta};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifacts::ChatArtifact;
use crate::ui::{copy_and_toast, toast};

pub(super) enum AnnotationDbOp {
    Add(CreateAnnotationInput),
    UpdateComment { id: String, comment: String },
    Resolve(Vec<(String, bool)>),
    Delete(String),
}

pub(super) struct AnnotationDbTask {
    pub(super) project_id: String,
    pub(super) chat_id: String,
    pub(super) artifact_id: String,
    pub(super) op: AnnotationDbOp,
}

pub(super) struct ArtifactAnnotationsState {
    pub(super) store: AnnotationStore,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
    pub(super) editing_id: Option<String>,
    pub(super) edit_input: Entity<InputState>,
    pub(super) show_resolved: bool,
    pub(super) preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) persist_queue: VecDeque<AnnotationDbTask>,
    pub(super) persist_task: Option<Task<()>>,
    /// Set when an `ArtifactsChanged` reload was deferred until `persist_queue` finishes draining.
    pub(super) deferred_db_sync: bool,
    /// Comment focused from its inline mark; listed first in a freshly scrolled drawer.
    pub(super) focused_id: Option<String>,
    pub(super) focus_nonce: usize,
    /// Raw browser selection text (`\n`/`\t` preserved) for HTML sandbox Copy / Ask Sage.
    pub(super) sandbox_copy_text: Option<String>,
}

impl ArtifactAnnotationsState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Update annotation comment…"));
        Self {
            store: AnnotationStore::new(),
            composer: None,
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

    pub(super) fn sync_from_db(&mut self, rows: &[ArtifactAnnotation]) {
        self.store = AnnotationStore::from_db_annotations(rows);
    }

    pub(super) fn reset_for_chat_switch(&mut self) {
        self.store = AnnotationStore::new();
        self.composer = None;
        self.editing_id = None;
        self.show_resolved = false;
        self.deferred_db_sync = false;
        self.focused_id = None;
        self.sandbox_copy_text = None;
    }

    pub(super) fn open_count_for(&self, artifact_id: &str) -> usize {
        self.store.counts_for(artifact_id).0
    }

    pub(super) fn items_for(&self, artifact_id: &str) -> Vec<AnnotationItem> {
        self.store
            .items_for(artifact_id)
            .into_iter()
            .cloned()
            .collect()
    }

    pub(super) fn open_items_for(&self, artifact_id: &str) -> Vec<AnnotationItem> {
        self.store
            .open_items_for(artifact_id)
            .into_iter()
            .cloned()
            .collect()
    }

    pub(super) fn pending_mark_for(
        &self,
        artifact_id: &str,
        cx: &App,
    ) -> Option<crate::agent::chat_pane::selectable_md::AnnotationMark> {
        let a = self.composer.as_ref()?.read(cx).anchor();
        (a.target_id == artifact_id && !a.quote.trim().is_empty()).then(|| {
            crate::agent::chat_pane::selectable_md::AnnotationMark {
                id: "__pending__".to_owned(),
                quote: a.quote.clone(),
                comment: "Adding comment…".to_owned(),
                meta: "Selected text".to_owned(),
                occurrence: crate::agent::chat_pane::selectable_md::occurrence_from_anchor(
                    &a.anchor_label,
                ),
                kind: crate::agent::chat_pane::selectable_md::AnnotationMarkKind::PendingHighlight,
            }
        })
    }
}

fn local_anchor(capture: &SelectionCapture, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if bw > 20.0 && bh > 20.0 {
        (
            f32::from(capture.anchor_position.x - bounds.origin.x),
            f32::from(capture.anchor_position.y - bounds.origin.y),
            bw,
            bh,
        )
    } else {
        (200.0, 72.0, 480.0, 400.0)
    }
}

pub(super) type PaneActionCb = Rc<dyn Fn(&mut Window, &mut App)>;
pub(super) type PaneIdActionCb = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub(super) fn on_pane(
    ent: &WeakEntity<AgentRightPane>,
    f: impl Fn(&mut AgentRightPane, &mut Window, &mut Context<AgentRightPane>) + 'static,
) -> PaneActionCb {
    let ent = ent.clone();
    Rc::new(move |win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, win, cx));
    })
}

pub(super) fn on_pane_id(
    ent: &WeakEntity<AgentRightPane>,
    f: impl Fn(&mut AgentRightPane, String, &mut Window, &mut Context<AgentRightPane>) + 'static,
) -> PaneIdActionCb {
    let ent = ent.clone();
    Rc::new(move |id, win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, id, win, cx));
    })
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
        let (ax, ay, vw, vh) =
            local_anchor(capture, self.artifact_annotations.preview_bounds.get());
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: sel.id.clone(),
            quote: capture.selected_text.clone(),
            anchor_label: format!("Selection · v{active_version}"),
            anchor_x: ax,
            anchor_y: ay,
        };
        let ent = cx.entity().downgrade();
        let (cap_c, art_c) = (capture.clone(), sel.clone());
        let raw_sel = self
            .artifact_annotations
            .sandbox_copy_text
            .clone()
            .unwrap_or_else(|| capture.selected_text.clone());
        let (q_a, t_a, id_a, q_cp) = (raw_sel.clone(), sel.title.clone(), sel.id.clone(), raw_sel);
        render_selection_popover(
            "rp-art",
            &anchor,
            vw,
            vh,
            false,
            p,
            SelectionPopoverCallbacks {
                on_comment: on_pane(&ent, move |pane, win, cx| {
                    pane.open_artifact_annotation_composer(
                        cap_c.clone(),
                        &art_c,
                        active_version,
                        win,
                        cx,
                    );
                }),
                on_ask_sage: on_pane(&ent, move |pane, _, cx| {
                    pane.artifact_editor.active_selection = None;
                    pane.artifact_annotations.sandbox_copy_text = None;
                    ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
                    if stage_citation_chip_in_composer(
                        &pane.state,
                        None,
                        ComposerCitationMeta {
                            source: CitationSource::Artifact,
                            quote: q_a.clone(),
                            comment: None,
                            source_label: Some(t_a.clone()),
                            message_id: None,
                            artifact_id: Some(id_a.clone()),
                            occurrence: 0,
                            anchor_pos: None,
                            anchor_scroll_y: None,
                        },
                        cx,
                    )
                    .is_some()
                    {
                        toast(&pane.state, "Added citation to composer.", false, cx);
                    }
                    cx.notify();
                }),
                on_copy: on_pane(&ent, move |pane, _, cx| {
                    pane.artifact_editor.active_selection = None;
                    pane.artifact_annotations.sandbox_copy_text = None;
                    ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
                    pane.artifact_editor.open_menu = None;
                    copy_and_toast(&pane.state, q_cp.clone(), "Copied selection.", cx);
                    cx.notify();
                }),
            },
        )
    }

    pub(super) fn open_artifact_annotation_composer(
        &mut self,
        capture: SelectionCapture,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pin_active_artifact(cx);
        self.artifact_editor.active_selection = None;
        self.artifact_annotations.sandbox_copy_text = None;
        self.artifact_editor.open_menu = None;
        ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);

        let (ax, ay, _, _) = local_anchor(&capture, self.artifact_annotations.preview_bounds.get());
        let chat_id = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| "draft".to_owned());
        let occurrence = capture.occurrence.unwrap_or_else(|| {
            capture.source_range.as_ref().map_or(0, |r| {
                let md = self
                    .artifact_editor
                    .draft_for(&chat_id, &art.id)
                    .map_or(art.markdown.as_str(), |d| d.edited.as_str());
                let marks = self.artifact_annotation_marks(&art.id, cx);
                let linked = link_annotation_marks(md, &marks.marks);
                occurrence_index_for_range(&linked, &capture.selected_text, r.start)
            })
        });
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote: capture.selected_text,
            anchor_label: format_selection_anchor(active_version, occurrence),
            anchor_x: ax,
            anchor_y: ay,
        };
        let voice_target_id = format!("artifact-{chat_id}-{}", art.id);
        let (from_db, ent, state) = (art.from_db, cx.entity().downgrade(), self.state.clone());
        let ent_save = ent.clone();
        let composer = cx.new(|cx| {
            AnnotationComposerView::new(
                state,
                voice_target_id,
                anchor,
                AnnotationComposerCallbacks {
                    on_save: Rc::new(move |saved_anchor, comment, _, cx| {
                        ent_save
                            .update(cx, |pane, cx| {
                                pane.save_artifact_annotation(
                                    saved_anchor,
                                    comment,
                                    active_version,
                                    from_db,
                                    cx,
                                )
                            })
                            .unwrap_or(false)
                    }),
                    on_cancel: on_pane(&ent, |pane, _, cx| {
                        pane.artifact_annotations.composer = None;
                        cx.notify();
                    }),
                    on_delete: None,
                },
                window,
                cx,
            )
        });
        self.artifact_annotations.composer = Some(composer);
        cx.notify();
    }

    fn save_artifact_annotation(
        &mut self,
        anchor: TextSelectionAnchor,
        comment: String,
        active_version: u32,
        from_db: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_enqueue_annotation_db_op(from_db, cx) {
            return false;
        }
        let added = match self.artifact_annotations.store.add(NewAnnotation {
            target_id: anchor.target_id,
            source: SelectionSource::ArtifactPreview,
            version: Some(u64::from(active_version.max(1))),
            quote: anchor.quote,
            anchor: anchor.anchor_label,
            comment,
            now_ms: now_millis(),
        }) {
            Ok(item) => item,
            Err(msg) => {
                toast(&self.state, msg, true, cx);
                return false;
            }
        };
        self.artifact_annotations.composer = None;
        if from_db {
            self.persist_add_annotation_async(&added, active_version, cx);
        }
        cx.notify();
        true
    }
}
