use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, SharedString, Styled as _, Window, div,
};

use super::super::composer::ComposerView;
use super::super::resolve_slot_chat_id;
use super::ChatPane;
use super::annotations::marks::{AnnotationMark, PENDING_MARK, PendingMark};
use super::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, ScopedAnnotationMarks, SelectionSource,
    TextSelectionAnchor, comment_card, pane_size, point_in_pane, render_selection_popover,
};
use super::selectable_md::{ActiveSelectionScope, SelectionCapture, pane_scope_container};
use sage_gpui_core::state::{
    CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, PendingArtifactFocus, WorkbenchState,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{copy_and_toast, toast};

type CloseCard = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct ChatSelectionState {
    pub(super) active_selection: Option<SelectionCapture>,
    body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) transcript_focus: gpui::FocusHandle,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
    pub(super) pending: Option<PendingMark>,
    opened_scroll_y: Option<f32>,
}

impl ChatSelectionState {
    pub(super) fn new(cx: &mut Context<ChatPane>) -> Self {
        Self {
            active_selection: None,
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            transcript_focus: cx.focus_handle(),
            composer: None,
            pending: None,
            opened_scroll_y: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.active_selection = None;
        self.composer = None;
        self.pending = None;
        self.opened_scroll_y = None;
    }

    fn citation(&self, capture: &SelectionCapture, scroll_y: f32) -> ComposerCitationMeta {
        ComposerCitationMeta {
            source: CitationSource::Transcript,
            quote: capture.selected_text.clone(),
            comment: None,
            source_label: None,
            message_id: capture.source_item_id.clone(),
            artifact_id: None,
            occurrence: capture.occurrence.unwrap_or(0),
            anchor_pos: Some(point_in_pane(
                capture.anchor_position,
                self.body_bounds.get(),
            )),
            anchor_scroll_y: Some(scroll_y),
        }
    }

    fn card_place(&self, scroll_y: f32, cx: &App) -> Option<(f32, f32)> {
        let anchor = self.composer.as_ref()?.read(cx).anchor();
        let Some(opened_at) = self.opened_scroll_y else {
            return Some((anchor.anchor_x, anchor.anchor_y));
        };
        let y = anchor.anchor_y + scroll_y - opened_at;
        let (_, height) = pane_size(self.body_bounds.get());
        (8.0..=height - 8.0)
            .contains(&y)
            .then_some((anchor.anchor_x, y))
    }
}

pub(super) fn wire_composer_citation_edit(
    composer: &Entity<ComposerView>,
    cx: &mut Context<ChatPane>,
) {
    let weak = cx.entity().downgrade();
    composer.update(cx, |comp, _| {
        comp.set_on_edit_citation(Rc::new(move |chip_id, win, cx| {
            let _ = weak.update(cx, |pane, cx| pane.edit_citation(chip_id, win, cx));
        }));
    });
}

pub(super) fn transcript_citation_marks(
    state: &WorkbenchState,
    chat_key: &str,
    pending: Option<&PendingMark>,
    pane: &Entity<ChatPane>,
) -> Option<ScopedAnnotationMarks> {
    let weak = pane.downgrade();
    let on_click = Arc::new(move |chip_id: &str, win: &mut Window, cx: &mut App| {
        if chip_id != PENDING_MARK {
            let _ = weak.update(cx, |pane, cx| {
                pane.edit_citation(chip_id.to_owned(), win, cx);
            });
        }
    });
    ScopedAnnotationMarks::for_transcript(state, chat_key, pending, on_click)
}

impl ChatPane {
    fn scroll_y(&self) -> f32 {
        f32::from(self.scroll_handle.offset().y)
    }

    fn citation_chat(&self, cx: &App) -> String {
        resolve_slot_chat_id(self.state.read(cx), self.slot)
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned())
    }

    pub(super) fn dismiss_composer_if_scrolled_out(&mut self, cx: &mut Context<Self>) {
        if self.selection.composer.is_some()
            && self.selection.card_place(self.scroll_y(), cx).is_none()
        {
            self.state
                .update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
            self.close_comment_card(cx);
        }
    }

    fn close_comment_card(&mut self, cx: &mut Context<Self>) {
        self.selection.composer = None;
        self.selection.pending = None;
        self.selection.opened_scroll_y = None;
        cx.notify();
    }

    fn leave_comment_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_comment_card(cx);
        window.focus(&self.composer_focus(cx), cx);
    }

    pub(super) fn dismiss_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_open = self.selection.active_selection.is_some();
        if is_open {
            self.clear_selection(cx);
            window.focus(&self.composer_focus(cx), cx);
        }
        is_open
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.active_selection = None;
        ActiveSelectionScope::clear_scope(self.scope(), cx);
        cx.notify();
    }

    fn comment_on(
        &mut self,
        capture: &SelectionCapture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_selection(cx);
        let cited = self.selection.citation(capture, self.scroll_y());
        self.selection.pending = cited.message_id.clone().map(|block| PendingMark {
            block,
            mark: AnnotationMark::pending(cited.quote.clone(), cited.occurrence),
        });
        self.selection.opened_scroll_y = cited.anchor_scroll_y;
        self.open_comment_card(cited, None, window, cx);
    }

    pub(super) fn edit_citation(
        &mut self,
        chip_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat_key = self.citation_chat(cx);
        let chips = self.state.read(cx).context_chips_for(&chat_key);
        let chip = chips.iter().find(|chip| chip.id == chip_id);
        let Some(mut cited) = chip.and_then(|chip| chip.citation.clone()) else {
            return;
        };
        if cited.source == CitationSource::Artifact {
            if let Some(id) = cited.artifact_id {
                self.state.update(cx, |s, cx| {
                    s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(id)), cx);
                });
            }
            return;
        }
        let (width, height) = pane_size(self.selection.body_bounds.get());
        let scroll_y = self.scroll_y();
        let place = cited.anchor_pos.zip(cited.anchor_scroll_y);
        let in_view = place
            .map(|((x, y), saved_at)| (x, y + scroll_y - saved_at))
            .filter(|(_, y)| (24.0..=height - 24.0).contains(y));
        self.selection.active_selection = None;
        self.selection.pending = None;
        self.selection.opened_scroll_y = in_view.map(|_| scroll_y);
        cited.anchor_pos = in_view.or(Some((width * 0.5, (height - 16.0).max(80.0))));
        self.open_comment_card(cited, Some(chip_id), window, cx);
    }

    fn open_comment_card(
        &mut self,
        mut cited: ComposerCitationMeta,
        edited_chip: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (chat_key, slot) = (self.citation_chat(cx), self.slot.tag());
        let voice_target = match &edited_chip {
            Some(chip) => format!("chat-{slot}-{chat_key}-edit-{chip}"),
            None => format!("chat-{slot}-{chat_key}"),
        };
        let (x, y) = cited.anchor_pos.unwrap_or_default();
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ChatTranscript,
            target_id: chat_key.clone(),
            quote: cited.quote.clone(),
            anchor_label: "Transcript".to_owned(),
            anchor_x: x,
            anchor_y: y,
        };
        let comment = cited.comment.take();
        let pane = cx.entity().downgrade();
        let (saving, closing) = (pane.clone(), pane.clone());
        let deleted = edited_chip.clone().map(|chip| (chat_key.clone(), chip));
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |_, comment, window, cx| {
                let comment = (!comment.trim().is_empty()).then_some(comment);
                let saved = saving.update(cx, |pane, cx| {
                    let saved = pane.state.update(cx, |s, cx| match &edited_chip {
                        Some(chip) => {
                            s.update_citation_chip(&chat_key, chip, comment, cx);
                            true
                        }
                        None => {
                            let cited = cited.clone();
                            let cited = ComposerCitationMeta { comment, ..cited };
                            s.upsert_citation_chip(&chat_key, cited, cx).is_some()
                        }
                    });
                    if saved {
                        pane.leave_comment_card(window, cx);
                    }
                    saved
                });
                saved.unwrap_or(false)
            }),
            on_cancel: Rc::new(move |window, cx| {
                let _ = closing.update(cx, |pane, cx| pane.leave_comment_card(window, cx));
            }),
            on_delete: deleted.map(|(chat_key, chip)| -> CloseCard {
                Rc::new(move |window, cx| {
                    let _ = pane.update(cx, |pane, cx| {
                        pane.state
                            .update(cx, |s, cx| s.remove_context_chip(&chat_key, &chip, cx));
                        pane.leave_comment_card(window, cx);
                    });
                })
            }),
        };
        let state = self.state.clone();
        self.selection.composer = Some(cx.new(|cx| {
            AnnotationComposerView::new(state, voice_target, anchor, comment, callbacks, window, cx)
        }));
        cx.notify();
    }

    fn cite(&mut self, capture: &SelectionCapture, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_selection(cx);
        window.focus(&self.composer_focus(cx), cx);
        let cited = self.selection.citation(capture, self.scroll_y());
        let chat_key = self.citation_chat(cx);
        add_citation(&self.state, &chat_key, cited, cx);
    }

    fn render_selection_actions(
        &self,
        capture: &SelectionCapture,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let pane = self.selection.body_bounds.get();
        let (commented, cited) = (capture.clone(), capture.clone());
        let copied = capture.selected_text.clone();
        render_selection_popover(
            &format!("chat-{}", self.slot.tag()),
            point_in_pane(capture.anchor_position, pane),
            pane_size(pane),
            p,
            cx.listener(move |this, _, window, cx| this.comment_on(&commented, window, cx)),
            cx.listener(move |this, _, window, cx| this.cite(&cited, window, cx)),
            cx.listener(move |this, _, _, cx| {
                this.clear_selection(cx);
                copy_and_toast(&this.state, copied.clone(), "Copied selection.", cx);
            }),
        )
    }
}

pub(in crate::agent) fn add_citation(
    state: &Entity<WorkbenchState>,
    chat_key: &str,
    cited: ComposerCitationMeta,
    cx: &mut App,
) {
    let added = state.update(cx, |s, cx| s.upsert_citation_chip(chat_key, cited, cx));
    if added.is_some() {
        toast(state, "Added citation to composer.", false, cx);
    }
}

pub(super) fn wrap_chat_scroll_with_selection_scope(
    pane: &ChatPane,
    scroll_area: AnyElement,
    p: &SagePalette,
    cx: &Context<ChatPane>,
) -> AnyElement {
    let (slot, scope, selection) = (pane.slot.tag(), pane.scope(), &pane.selection);
    let capture = selection.active_selection.as_ref().filter(|capture| {
        selection.composer.is_none() && capture.scope == scope && !capture.selected_text.is_empty()
    });
    let card = selection.composer.clone().and_then(|card| {
        let place = selection.card_place(pane.scroll_y(), cx)?;
        let size = pane_size(selection.body_bounds.get());
        Some(comment_card(
            format!("chat-ann-comp-{slot}"),
            card,
            place,
            size,
        ))
    });
    let focus = selection.transcript_focus.clone();
    let transcript = pane_scope_container(
        SharedString::from(format!("chat-scope-{slot}")),
        scope,
        None,
    )
    .debug_selector(move || format!("chat-scope-{slot}"))
    .track_focus(&selection.transcript_focus)
    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
        if !focus.contains_focused(window, cx) {
            window.focus(&focus, cx);
        }
    })
    .on_key_down(cx.listener(|this, event, window, cx| {
        this.handle_transcript_key_down(event, window, cx);
    }))
    .size_full()
    .child(scroll_area);
    div()
        .relative()
        .size_full()
        .child(sage_gpui_core::popover::bounds_tracker(
            selection.body_bounds.clone(),
        ))
        .child(transcript)
        .children(capture.map(|capture| pane.render_selection_actions(capture, p, cx)))
        .children(card)
        .into_any_element()
}
