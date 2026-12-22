//! Scope-isolated text selection popover (`Comment | Ask Sage | Copy`), floating ChatGPT-parity
//! comment popover above highlighted transcript text, and live Blue `AnnotationMarks` projection
//! over staged transcript citation chips.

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
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationEditSeed,
    SelectionPopoverCallbacks, SelectionSource, TextSelectionAnchor, clamp_comment_popover,
    comment_popover_width, render_selection_popover, stage_citation_chip_in_composer,
};
use super::draft::local_selection_anchor;
use super::selectable_md::{
    ActiveSelectionScope, AnnotationMark, AnnotationMarks, ChatScopeSlot, SelectionCapture,
    SelectionScope, scope_container,
};
use crate::state::{CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, toast};

pub(super) struct ChatSelectionState {
    pub(super) active_selection: Option<SelectionCapture>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) transcript_focus: gpui::FocusHandle,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
}

impl ChatSelectionState {
    pub(super) fn new(cx: &mut Context<ChatPane>) -> Self {
        Self {
            active_selection: None,
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            transcript_focus: cx.focus_handle(),
            composer: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.active_selection = None;
        self.composer = None;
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

/// Projects staged `CitationSource::Transcript` chips for `chat_key` into live Blue
/// `AnnotationMarks` so highlighted transcript text shows crisp Blue highlights with click-to-edit.
/// Returns an empty `AnnotationMarks` when no transcript citations are staged so `SelectableMarkdown`
/// clears stale Blue ranges immediately after send or delete.
pub(super) fn transcript_citation_marks(
    state: &WorkbenchState,
    chat_key: &str,
    pane: &Entity<ChatPane>,
) -> AnnotationMarks {
    let marks: Vec<AnnotationMark> = state
        .context_chips_for(chat_key)
        .iter()
        .filter_map(|chip| {
            let meta = chip.citation.as_ref()?;
            if meta.source != CitationSource::Transcript {
                return None;
            }
            let comment = meta
                .comment
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .unwrap_or("Quoted in composer")
                .to_owned();
            Some(AnnotationMark {
                id: chip.id.clone(),
                quote: meta.quote.clone(),
                comment,
                meta: "Citation · Click to edit".to_owned(),
                occurrence: meta.occurrence,
            })
        })
        .collect();
    let weak = pane.downgrade();
    AnnotationMarks {
        marks: Arc::new(marks),
        on_click: Arc::new(move |chip_id, win, cx| {
            let id = chip_id.to_owned();
            let _ = weak.update(cx, |pane, cx| {
                pane.open_edit_citation_composer(id, win, cx);
            });
        }),
    }
}

fn pane_viewport_size(bounds: Bounds<Pixels>) -> (f32, f32) {
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if bw > 20.0 && bh > 20.0 {
        (bw, bh)
    } else {
        (640.0, 480.0)
    }
}

impl ChatPane {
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
        let occurrence = capture.occurrence.unwrap_or(0);
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ChatTranscript,
            target_id: chat_key.clone(),
            quote: capture.selected_text,
            anchor_label: "Transcript".to_owned(),
            anchor_x: ax,
            anchor_y: ay,
        };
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
                        let _ = ent_save.update(cx, |pane, cx| {
                            let opt_comment = (!comment.trim().is_empty()).then_some(comment);
                            stage_citation_chip_in_composer(
                                &pane.state,
                                Some(&saved_anchor.target_id),
                                ComposerCitationMeta {
                                    source: CitationSource::Transcript,
                                    quote: saved_anchor.quote,
                                    comment: opt_comment,
                                    source_label: None,
                                    occurrence,
                                    anchor_pos: Some((
                                        saved_anchor.anchor_x,
                                        saved_anchor.anchor_y,
                                    )),
                                },
                                cx,
                            );
                            pane.selection.composer = None;
                            cx.notify();
                        });
                    }),
                    on_cancel: on_chat(&ent, |pane, _, cx| {
                        pane.selection.composer = None;
                        cx.notify();
                    }),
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
        let (vw, vh) = pane_viewport_size(self.selection.body_bounds.get());
        let (ax, ay) = meta.anchor_pos.unwrap_or((vw * 0.5, (vh - 24.0).max(80.0)));
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ChatTranscript,
            target_id: chat_key.clone(),
            quote: meta.quote,
            anchor_label: meta.source_label.unwrap_or_else(|| "Transcript".to_owned()),
            anchor_x: ax,
            anchor_y: ay,
        };
        let voice_target_id = format!("chat-{}-{chat_key}-edit-{chip_id}", self.slot.tag());
        let (ent, state) = (cx.entity().downgrade(), self.state.clone());
        let (ent_save, ent_del) = (ent.clone(), ent.clone());
        let (save_key, save_id) = (chat_key.clone(), chip_id.clone());
        let (del_key, del_id) = (chat_key, chip_id.clone());
        let composer = cx.new(|cx| {
            AnnotationComposerView::new_for_edit(
                state,
                voice_target_id,
                anchor,
                AnnotationEditSeed {
                    id: chip_id,
                    initial_comment: meta.comment,
                },
                AnnotationComposerCallbacks {
                    on_save: Rc::new(move |_, comment, _, cx| {
                        let _ = ent_save.update(cx, |pane, cx| {
                            let opt = (!comment.trim().is_empty()).then_some(comment);
                            pane.state.update(cx, |s, cx| {
                                s.update_citation_chip(&save_key, &save_id, opt, cx);
                            });
                            pane.selection.composer = None;
                            cx.notify();
                        });
                    }),
                    on_cancel: on_chat(&ent, |pane, _, cx| {
                        pane.selection.composer = None;
                        cx.notify();
                    }),
                    on_delete: Some(Rc::new(move |_, cx| {
                        let _ = ent_del.update(cx, |pane, cx| {
                            pane.state.update(cx, |s, cx| {
                                s.remove_context_chip(&del_key, &del_id, cx);
                            });
                            pane.selection.composer = None;
                            cx.notify();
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

pub(super) fn wrap_chat_scroll_with_selection_scope(
    pane_ref: &ChatPane,
    chat_id: Option<&str>,
    scroll_area: AnyElement,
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
    let composer_overlay = pane_ref.selection.composer.clone().map(|comp| {
        let (vw, vh) = pane_viewport_size(pane_ref.selection.body_bounds.get());
        let anchor = comp.read(cx).anchor();
        let width = comment_popover_width(vw);
        let pos = clamp_comment_popover(anchor.anchor_x, anchor.anchor_y, vw, vh);
        div()
            .id(SharedString::from(format!("chat-ann-comp-{slot_tag}")))
            .absolute()
            .left(px(pos.left))
            .top(px(pos.top))
            .w(px(width))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(comp)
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
        .flex_1()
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
    let anchor = TextSelectionAnchor {
        source: SelectionSource::ChatTranscript,
        target_id: chat_key.to_owned(),
        quote: cap.selected_text.clone(),
        anchor_label: "Transcript".to_owned(),
        anchor_x: ax,
        anchor_y: ay,
    };
    let ent = cx.entity().downgrade();
    let (cap_c, key_c, key_a) = (cap.clone(), chat_key.to_owned(), chat_key.to_owned());
    let (q_a, q_cp) = (cap.selected_text.clone(), cap.selected_text.clone());
    let occurrence = cap.occurrence.unwrap_or(0);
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
                if stage_citation_chip_in_composer(
                    &pane.state,
                    Some(&key_a),
                    ComposerCitationMeta {
                        source: CitationSource::Transcript,
                        quote: q_a.clone(),
                        comment: None,
                        source_label: None,
                        occurrence,
                        anchor_pos: Some((ax, ay)),
                    },
                    cx,
                )
                .is_some()
                {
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
