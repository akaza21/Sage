//! Scope-isolated text selection popover (`Comment | Ask Sage | Copy`), floating ChatGPT-parity
//! comment popover above highlighted transcript text, live scroll tracking, and message-scoped
//! Blue `AnnotationMarks` projection over staged transcript citation chips.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, SharedString, Styled as _, WeakEntity,
    Window, div, prelude::*, px,
};

use super::super::composer::ComposerView;
use super::super::resolve_slot_chat_id;
use super::ChatPane;
use super::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationEditSeed, ScopedAnnotationMarks,
    SelectionPopoverCallbacks, clamp_comment_popover, comment_popover_width,
    render_selection_popover, stage_citation_chip_in_composer,
};
use super::draft::local_selection_anchor;
use super::selectable_md::{
    ActiveSelectionScope, ChatScopeSlot, SelectionCapture, SelectionScope, scope_container,
};
use crate::state::{CitationSource, DRAFT_CHAT_KEY, PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, toast};

pub(super) struct ChatSelectionState {
    pub(super) active_selection: Option<SelectionCapture>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) transcript_focus: gpui::FocusHandle,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
    /// `(message_id, quote, occurrence)` kept visibly Blue while the floating comment card is open.
    pub(super) pending_highlight: Option<(String, String, usize)>,
    /// Transcript `scroll_handle.offset().y` when the floating comment card opened (`None` when
    /// anchored near the composer fallback).
    pub(super) opened_scroll_y: Option<f32>,
}

impl ChatSelectionState {
    pub(super) fn new(cx: &mut Context<ChatPane>) -> Self {
        Self {
            active_selection: None,
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            transcript_focus: cx.focus_handle(),
            composer: None,
            pending_highlight: None,
            opened_scroll_y: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.active_selection = None;
        self.composer = None;
        self.pending_highlight = None;
        self.opened_scroll_y = None;
    }
}

type ChatActionCb = Rc<dyn Fn(&mut Window, &mut App)>;

fn on_chat(
    ent: &WeakEntity<ChatPane>,
    f: impl Fn(&mut ChatPane, &mut Window, &mut Context<ChatPane>) + 'static,
) -> ChatActionCb {
    let ent = ent.clone();
    Rc::new(move |win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, win, cx));
    })
}

pub(super) fn wire_composer_citation_edit(
    composer: &Entity<ComposerView>,
    cx: &mut Context<ChatPane>,
) {
    let weak = cx.entity().downgrade();
    composer.update(cx, |comp, _| {
        comp.set_on_edit_citation(Rc::new(move |chip_id, win, cx| {
            let _ = weak.update(cx, |pane, cx| {
                pane.open_edit_citation_composer(chip_id, win, cx);
            });
        }));
    });
}

pub(super) fn transcript_citation_marks(
    state: &WorkbenchState,
    chat_key: &str,
    pending_highlight: Option<&(String, String, usize)>,
    pane: &Entity<ChatPane>,
) -> Option<ScopedAnnotationMarks> {
    let weak = pane.downgrade();
    let on_click = Arc::new(move |chip_id: &str, win: &mut Window, cx: &mut App| {
        if chip_id == "__pending__" {
            return;
        }
        let id = chip_id.to_owned();
        let _ = weak.update(cx, |pane, cx| {
            pane.open_edit_citation_composer(id, win, cx);
        });
    });
    ScopedAnnotationMarks::for_transcript(state, chat_key, pending_highlight, on_click)
}

impl ChatPane {
    pub(super) fn dismiss_composer_if_scrolled_out(&mut self, cx: &mut Context<Self>) {
        let Some(comp) = self.selection.composer.as_ref() else {
            return;
        };
        let (_, vh) = ScopedAnnotationMarks::pane_viewport_size(self.selection.body_bounds.get());
        let anchor_y = comp.read(cx).anchor().anchor_y;
        let cur_scroll_y = f32::from(self.scroll_handle.offset().y);
        if ScopedAnnotationMarks::live_popover_y(
            anchor_y,
            self.selection.opened_scroll_y,
            cur_scroll_y,
            vh,
        )
        .is_none()
        {
            self.state
                .update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
            self.close_selection_composer(cx);
        }
    }

    fn close_selection_composer(&mut self, cx: &mut Context<Self>) {
        self.selection.composer = None;
        self.selection.pending_highlight = None;
        self.selection.opened_scroll_y = None;
        cx.notify();
    }

    fn open_chat_annotation_composer(
        &mut self,
        capture: SelectionCapture,
        chat_key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        self.selection.active_selection = None;
        ActiveSelectionScope::clear_scope(scope, cx);

        let (ax, ay, _, _) = local_selection_anchor(&capture, self.selection.body_bounds.get());
        let (occ, message_id, scroll_y) = (
            capture.occurrence.unwrap_or(0),
            capture.source_item_id.clone(),
            f32::from(self.scroll_handle.offset().y),
        );
        self.selection.pending_highlight = message_id
            .clone()
            .map(|mid| (mid, capture.selected_text.clone(), occ));
        self.selection.opened_scroll_y = Some(scroll_y);
        let anchor = ScopedAnnotationMarks::transcript_anchor(
            chat_key.clone(),
            capture.selected_text,
            ax,
            ay,
        );
        let voice_target_id = format!("chat-{}-{chat_key}", self.slot.tag());
        let (ent, state) = (cx.entity().downgrade(), self.state.clone());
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
                                let opt = (!comment.trim().is_empty()).then_some(comment);
                                let meta = ScopedAnnotationMarks::transcript_meta(
                                    saved_anchor.quote,
                                    opt,
                                    message_id.clone(),
                                    occ,
                                    (saved_anchor.anchor_x, saved_anchor.anchor_y),
                                    scroll_y,
                                );
                                let ok = stage_citation_chip_in_composer(
                                    &pane.state,
                                    Some(&saved_anchor.target_id),
                                    meta,
                                    cx,
                                )
                                .is_some();
                                if ok {
                                    pane.close_selection_composer(cx);
                                }
                                ok
                            })
                            .unwrap_or(false)
                    }),
                    on_cancel: on_chat(&ent, |pane, _, cx| pane.close_selection_composer(cx)),
                    on_delete: None,
                },
                window,
                cx,
            )
        });
        self.selection.composer = Some(composer);
        cx.notify();
    }

    pub(super) fn open_edit_citation_composer(
        &mut self,
        chip_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat_key = resolve_slot_chat_id(self.state.read(cx), self.slot)
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let meta = self
            .state
            .read(cx)
            .context_chips_for(&chat_key)
            .iter()
            .find(|c| c.id == chip_id)
            .and_then(|c| c.citation.clone());
        let Some(meta) = meta else {
            return;
        };
        if meta.source != CitationSource::Transcript {
            if let Some(aid) = meta.artifact_id {
                self.state.update(cx, |s, cx| {
                    s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(aid)), cx);
                });
            }
            return;
        }
        let (vw, vh) = ScopedAnnotationMarks::pane_viewport_size(self.selection.body_bounds.get());
        let cur_scroll_y = f32::from(self.scroll_handle.offset().y);
        let ((ax, ay), track_scroll) = ScopedAnnotationMarks::resolve_edit_anchor(
            meta.anchor_pos,
            meta.anchor_scroll_y,
            cur_scroll_y,
            vw,
            vh,
        );
        self.selection.pending_highlight = None;
        self.selection.opened_scroll_y = track_scroll;
        let anchor = ScopedAnnotationMarks::transcript_anchor(chat_key.clone(), meta.quote, ax, ay);
        let voice_target_id = format!("chat-{}-{chat_key}-edit-{chip_id}", self.slot.tag());
        let (ent, state) = (cx.entity().downgrade(), self.state.clone());
        let (ent_save, ent_del) = (ent.clone(), ent.clone());
        let (save_key, save_id, del_key, del_id) =
            (chat_key.clone(), chip_id.clone(), chat_key, chip_id.clone());
        let seed = AnnotationEditSeed {
            id: chip_id,
            initial_comment: meta.comment,
        };
        let composer = cx.new(|cx| {
            AnnotationComposerView::new_for_edit(
                state,
                voice_target_id,
                anchor,
                seed,
                AnnotationComposerCallbacks {
                    on_save: Rc::new(move |_, comment, _, cx| {
                        let _ = ent_save.update(cx, |pane, cx| {
                            let opt = (!comment.trim().is_empty()).then_some(comment);
                            pane.state.update(cx, |s, cx| {
                                s.update_citation_chip(&save_key, &save_id, opt, cx)
                            });
                            pane.close_selection_composer(cx);
                        });
                        true
                    }),
                    on_cancel: on_chat(&ent, |pane, _, cx| pane.close_selection_composer(cx)),
                    on_delete: Some(Rc::new(move |_, cx| {
                        let _ = ent_del.update(cx, |pane, cx| {
                            pane.state
                                .update(cx, |s, cx| s.remove_context_chip(&del_key, &del_id, cx));
                            pane.close_selection_composer(cx);
                        });
                    })),
                },
                window,
                cx,
            )
        });
        self.selection.active_selection = None;
        self.selection.composer = Some(composer);
        cx.notify();
    }
}

const SHRINKS_BEFORE_THE_REQUEST: f32 = 1_000_000.0;

pub(super) fn wrap_chat_scroll_with_selection_scope(
    pane_ref: &ChatPane,
    chat_id: Option<&str>,
    scroll_area: AnyElement,
    ends_with_request: bool,
    p: &SagePalette,
    cx: &Context<ChatPane>,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let chat_key = chat_id.unwrap_or(DRAFT_CHAT_KEY).to_owned();
    let tracker = crate::popover::bounds_tracker(pane_ref.selection.body_bounds.clone());
    let popover = pane_ref
        .selection
        .composer
        .is_none()
        .then_some(pane_ref.selection.active_selection.as_ref())
        .flatten()
        .filter(|cap| cap.scope == scope && !cap.selected_text.is_empty())
        .map(|cap| render_chat_selection_popover(pane_ref, cap, &chat_key, slot_tag, scope, p, cx));
    let composer_overlay = pane_ref.selection.composer.clone().and_then(|comp| {
        let (vw, vh) =
            ScopedAnnotationMarks::pane_viewport_size(pane_ref.selection.body_bounds.get());
        let anchor = comp.read(cx).anchor();
        let cur_scroll_y = f32::from(pane_ref.scroll_handle.offset().y);
        let live_y = ScopedAnnotationMarks::live_popover_y(
            anchor.anchor_y,
            pane_ref.selection.opened_scroll_y,
            cur_scroll_y,
            vh,
        )?;
        let pos = clamp_comment_popover(anchor.anchor_x, live_y, vw, vh);
        Some(
            div()
                .id(SharedString::from(format!("chat-ann-comp-{slot_tag}")))
                .absolute()
                .left(px(pos.left))
                .top(px(pos.top))
                .w(px(comment_popover_width(vw)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(comp),
        )
    });
    let transcript_fh = pane_ref.selection.transcript_focus.clone();
    let click_fh = transcript_fh.clone();
    let scoped = scope_container(
        SharedString::from(format!("chat-scope-{slot_tag}")),
        scope,
        None,
    )
    .debug_selector(move || format!("chat-scope-{slot_tag}"))
    .track_focus(&transcript_fh)
    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
        if !click_fh.contains_focused(window, cx) {
            window.focus(&click_fh, cx);
        }
    })
    .on_key_down(cx.listener(|this, ev, window, cx| {
        this.handle_transcript_key_down(ev, window, cx);
    }))
    .size_full()
    .child(scroll_area);
    div()
        .relative()
        .map(|area| {
            if ends_with_request {
                area.flex_shrink(SHRINKS_BEFORE_THE_REQUEST)
            } else {
                area.flex_1()
            }
        })
        .min_h_0()
        .w_full()
        .child(tracker)
        .child(scoped)
        .when_some(popover, |d, pop| d.child(pop))
        .when_some(composer_overlay, |d, comp| d.child(comp))
        .into_any_element()
}

fn render_chat_selection_popover(
    pane_ref: &ChatPane,
    cap: &SelectionCapture,
    chat_key: &str,
    slot_tag: &str,
    scope: SelectionScope,
    p: &SagePalette,
    cx: &Context<ChatPane>,
) -> AnyElement {
    let (ax, ay, vw, vh) = local_selection_anchor(cap, pane_ref.selection.body_bounds.get());
    let anchor = ScopedAnnotationMarks::transcript_anchor(
        chat_key.to_owned(),
        cap.selected_text.clone(),
        ax,
        ay,
    );
    let ent = cx.entity().downgrade();
    let (cap_c, key_c, key_a) = (cap.clone(), chat_key.to_owned(), chat_key.to_owned());
    let (q_a, q_cp) = (cap.selected_text.clone(), cap.selected_text.clone());
    let occurrence = cap.occurrence.unwrap_or(0);
    let msg_id = cap.source_item_id.clone();
    render_selection_popover(
        &format!("chat-{slot_tag}"),
        &anchor,
        vw,
        vh,
        false,
        p,
        SelectionPopoverCallbacks {
            on_comment: on_chat(&ent, move |pane, win, cx| {
                pane.open_chat_annotation_composer(cap_c.clone(), key_c.clone(), win, cx);
            }),
            on_ask_sage: on_chat(&ent, move |pane, _, cx| {
                pane.selection.active_selection = None;
                ActiveSelectionScope::clear_scope(scope, cx);
                let scroll_y = f32::from(pane.scroll_handle.offset().y);
                let meta = ScopedAnnotationMarks::transcript_meta(
                    q_a.clone(),
                    None,
                    msg_id.clone(),
                    occurrence,
                    (ax, ay),
                    scroll_y,
                );
                if stage_citation_chip_in_composer(&pane.state, Some(&key_a), meta, cx).is_some() {
                    toast(&pane.state, "Added citation to composer.", false, cx);
                }
                cx.notify();
            }),
            on_copy: on_chat(&ent, move |pane, _, cx| {
                pane.selection.active_selection = None;
                ActiveSelectionScope::clear_scope(scope, cx);
                copy_and_toast(&pane.state, q_cp.clone(), "Copied selection.", cx);
                cx.notify();
            }),
        },
    )
}
