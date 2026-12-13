//! Highlight-to-Annotate popover, voice-enabled `AnnotationComposerView`, and `Comments` panel
//! wired cleanly to `AnnotationStore` + off-thread `artifacts.db` persistence for `AgentRightPane`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Styled as _, Task, WeakEntity, Window,
    canvas, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use sage_core::artifacts::ArtifactAnnotation;
use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationItem, AnnotationPanelCallbacks,
    AnnotationPanelProps, AnnotationStatus, AnnotationStore, NewAnnotation,
    SelectionPopoverCallbacks, SelectionSource, TextSelectionAnchor,
    quote_selection_to_active_composer, render_annotation_panel, render_selection_popover,
};
use crate::agent::chat_pane::selectable_md::{
    ActiveSelectionScope, SelectionCapture, SelectionScope,
};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

pub(super) struct ArtifactAnnotationsState {
    pub(super) store: AnnotationStore,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
    pub(super) editing_id: Option<String>,
    pub(super) edit_input: Entity<InputState>,
    pub(super) show_resolved: bool,
    pub(super) preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) persist_task: Option<Task<()>>,
}

impl ArtifactAnnotationsState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Update annotation comment..."));
        Self {
            store: AnnotationStore::new(),
            composer: None,
            editing_id: None,
            edit_input,
            show_resolved: false,
            preview_bounds: Rc::new(Cell::new(Bounds::default())),
            persist_task: None,
        }
    }

    pub(super) fn sync_from_db(&mut self, rows: &[ArtifactAnnotation]) {
        self.store = AnnotationStore::from_db_annotations(rows);
    }

    pub(super) fn reset_for_chat_switch(&mut self) {
        self.store = AnnotationStore::new();
        self.composer = None;
        self.editing_id = None;
        self.show_resolved = false;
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
}

pub(super) fn bounds_tracker(slot: Rc<Cell<Bounds<Pixels>>>) -> AnyElement {
    canvas(move |bounds, _, _| slot.set(bounds), |_, _, _, _| {})
        .absolute()
        .inset_0()
        .into_any_element()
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

type PaneActionCb = Rc<dyn Fn(&mut Window, &mut App)>;
type PaneIdActionCb = Rc<dyn Fn(String, &mut Window, &mut App)>;

fn on_pane(
    ent: &WeakEntity<AgentRightPane>,
    f: impl Fn(&mut AgentRightPane, &mut Window, &mut Context<AgentRightPane>) + 'static,
) -> PaneActionCb {
    let ent = ent.clone();
    Rc::new(move |win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, win, cx));
    })
}

fn on_pane_id(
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
        let (q_a, t_a, q_cp) = (
            capture.selected_text.clone(),
            sel.title.clone(),
            capture.selected_text.clone(),
        );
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
                    ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
                    quote_selection_to_active_composer(&pane.state, &q_a, Some(&t_a), cx);
                    pane.artifact_toast("Quoted selection in composer.", false, cx);
                    cx.notify();
                }),
                on_copy: on_pane(&ent, move |pane, _, cx| {
                    pane.artifact_editor.active_selection = None;
                    ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);
                    pane.copy_text_with_toast(q_cp.clone(), "Copied selection.", cx);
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
        self.artifact_editor.open_menu = None;
        ActiveSelectionScope::clear_scope(SelectionScope::ArtifactPane, cx);

        let (ax, ay, _, _) = local_anchor(&capture, self.artifact_annotations.preview_bounds.get());
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: art.id.clone(),
            quote: capture.selected_text,
            anchor_label: format!("Selection · v{active_version}"),
            anchor_x: ax,
            anchor_y: ay,
        };
        let chat_id = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| "draft".to_owned());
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
                        let _ = ent_save.update(cx, |pane, cx| {
                            pane.save_artifact_annotation(
                                saved_anchor,
                                comment,
                                active_version,
                                from_db,
                                cx,
                            );
                        });
                    }),
                    on_cancel: on_pane(&ent, |pane, _, cx| {
                        pane.artifact_annotations.composer = None;
                        cx.notify();
                    }),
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
    ) {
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
                self.artifact_toast(msg, true, cx);
                return;
            }
        };
        self.artifact_annotations.composer = None;
        if from_db {
            self.persist_add_annotation_async(&added, active_version, cx);
        }
        cx.notify();
    }

    fn save_edit_artifact_annotation(&mut self, id: String, cx: &mut Context<Self>) {
        let text = self
            .artifact_annotations
            .edit_input
            .read(cx)
            .value()
            .to_string();
        match self.artifact_annotations.store.edit_comment(&id, text) {
            Ok(_) => {
                self.artifact_annotations.editing_id = None;
                cx.notify();
            }
            Err(msg) => self.artifact_toast(msg, true, cx),
        }
    }

    pub(super) fn render_artifact_annotations_panel(
        &self,
        sel: &ChatArtifact,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let items = self.artifact_annotations.items_for(&sel.id);
        let (aid_r, aid_d, from_db) = (sel.id.clone(), sel.id.clone(), sel.from_db);
        let ent = cx.entity().downgrade();
        let cb = AnnotationPanelCallbacks {
            on_toggle_collapse: on_pane(&ent, |t, _, cx| t.toggle_artifact_comments(cx)),
            on_toggle_show_resolved: on_pane(&ent, |t, _, cx| {
                t.artifact_annotations.show_resolved = !t.artifact_annotations.show_resolved;
                cx.notify();
            }),
            on_toggle_resolve: on_pane_id(&ent, move |t, id, _, cx| {
                if let Some(st) = t
                    .artifact_annotations
                    .store
                    .toggle_resolved(&id, now_millis())
                {
                    if from_db {
                        t.persist_resolve_annotations_async(
                            aid_r.clone(),
                            vec![(id, st == AnnotationStatus::Resolved)],
                            cx,
                        );
                    }
                    cx.notify();
                }
            }),
            on_start_edit: on_pane_id(&ent, |t, id, win, cx| {
                if let Some(body) = t
                    .artifact_annotations
                    .store
                    .get(&id)
                    .map(|i| i.comment.clone())
                {
                    t.artifact_annotations.editing_id = Some(id);
                    t.artifact_annotations.edit_input.update(cx, |inp, cx| {
                        inp.set_value(body, win, cx);
                        inp.focus(win, cx);
                    });
                    cx.notify();
                }
            }),
            on_save_edit: on_pane_id(&ent, |t, id, _, cx| t.save_edit_artifact_annotation(id, cx)),
            on_cancel_edit: on_pane(&ent, |t, _, cx| {
                t.artifact_annotations.editing_id = None;
                cx.notify();
            }),
            on_delete: on_pane_id(&ent, move |t, id, _, cx| {
                if t.artifact_annotations.store.delete(&id) {
                    if t.artifact_annotations.editing_id.as_deref() == Some(id.as_str()) {
                        t.artifact_annotations.editing_id = None;
                    }
                    if from_db {
                        t.persist_delete_annotation_async(aid_d.clone(), id, cx);
                    }
                    cx.notify();
                }
            }),
            on_send_to_chat: on_pane(&ent, |t, _, cx| t.send_artifact_feedback_to_chat(cx)),
        };
        let panel = render_annotation_panel(
            &AnnotationPanelProps {
                id_prefix: "rp-art",
                collapsed: false,
                show_resolved: self.artifact_annotations.show_resolved,
                annotations: &items,
                editing_id: self.artifact_annotations.editing_id.as_deref(),
                edit_input: Some(&self.artifact_annotations.edit_input),
            },
            p,
            cb,
        );
        div()
            .id("rp-art-annotations-panel-wrap")
            .flex_shrink_0()
            .max_h(px(280.0))
            .overflow_y_scrollbar()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element()
    }
}
