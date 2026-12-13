//! Scope-isolated text selection popover (`Comment | Ask Sage | Copy`), voice-enabled
//! `AnnotationComposerView`, and transcript notes panel for `ChatPane`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, SharedString,
    Styled as _, Subscription, WeakEntity, Window, canvas, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;
use sage_core::time::now_millis;

use super::ChatPane;
use super::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationPanelCallbacks,
    AnnotationPanelProps, AnnotationStore, NewAnnotation, SelectionPopoverCallbacks,
    SelectionSource, TextSelectionAnchor, compose_transcript_quotes_feedback,
    quote_selection_to_active_composer, render_annotation_panel, render_selection_popover,
    send_annotations_feedback_to_active_composer,
};
use super::selectable_md::{
    ActiveSelectionScope, ChatScopeSlot, SelectionCapture, SelectionScope, scope_container,
};
use crate::state::DRAFT_CHAT_KEY;
use crate::theme::SagePalette;

pub(super) struct ChatSelectionState {
    pub(super) active_selection: Option<SelectionCapture>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) annotations: AnnotationStore,
    pub(super) composer: Option<Entity<AnnotationComposerView>>,
    pub(super) panel_collapsed: bool,
    pub(super) show_resolved: bool,
    pub(super) editing_id: Option<String>,
    pub(super) edit_input: Entity<InputState>,
}

impl ChatSelectionState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ChatPane>) -> (Self, Subscription) {
        let edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Update annotation comment..."));
        let edit_sub = cx.subscribe_in(&edit_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. })
                && let Some(id) = this.selection.editing_id.clone()
            {
                this.save_chat_annotation_edit(id, cx);
            }
        });
        (
            Self {
                active_selection: None,
                body_bounds: Rc::new(Cell::new(Bounds::default())),
                annotations: AnnotationStore::new(),
                composer: None,
                panel_collapsed: true,
                show_resolved: false,
                editing_id: None,
                edit_input,
            },
            edit_sub,
        )
    }

    pub(super) fn clear(&mut self) {
        self.active_selection = None;
        self.composer = None;
        self.editing_id = None;
    }
}

pub(super) fn register_chat_selection_listener(slot_tag: &str, cx: &mut Context<ChatPane>) {
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let weak = cx.entity().downgrade();
    ActiveSelectionScope::set_listener(
        scope,
        Rc::new(move |capture, _, cx| {
            let _ = weak.update(cx, |pane, cx| {
                pane.selection.active_selection = capture;
                cx.notify();
            });
        }),
        cx,
    );
    cx.on_release(move |_, cx| ActiveSelectionScope::clear_listener(scope, cx))
        .detach();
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
        (260.0, 80.0, 640.0, 480.0)
    }
}

type ChatActionCb = Rc<dyn Fn(&mut Window, &mut App)>;
type ChatIdActionCb = Rc<dyn Fn(String, &mut Window, &mut App)>;

fn on_chat(
    ent: &WeakEntity<ChatPane>,
    f: impl Fn(&mut ChatPane, &mut Window, &mut Context<ChatPane>) + 'static,
) -> ChatActionCb {
    let ent = ent.clone();
    Rc::new(move |win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, win, cx));
    })
}

fn on_chat_id(
    ent: &WeakEntity<ChatPane>,
    f: impl Fn(&mut ChatPane, String, &mut Window, &mut Context<ChatPane>) + 'static,
) -> ChatIdActionCb {
    let ent = ent.clone();
    Rc::new(move |id, win, cx| {
        let _ = ent.update(cx, |pane, cx| f(pane, id, win, cx));
    })
}

impl ChatPane {
    fn chat_toast(&self, msg: &'static str, is_error: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.push_toast(msg, is_error);
            cx.notify();
        });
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

        let (ax, ay, _, _) = local_anchor(&capture, self.selection.body_bounds.get());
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
                            match pane.selection.annotations.add(NewAnnotation {
                                target_id: saved_anchor.target_id,
                                source: SelectionSource::ChatTranscript,
                                version: None,
                                quote: saved_anchor.quote,
                                anchor: saved_anchor.anchor_label,
                                comment,
                                now_ms: now_millis(),
                            }) {
                                Ok(_) => {
                                    pane.selection.composer = None;
                                    pane.selection.panel_collapsed = false;
                                }
                                Err(msg) => pane.chat_toast(msg, true, cx),
                            }
                            cx.notify();
                        });
                    }),
                    on_cancel: on_chat(&ent, |pane, _, cx| {
                        pane.selection.composer = None;
                        cx.notify();
                    }),
                },
                window,
                cx,
            )
        });
        self.selection.composer = Some(composer);
        cx.notify();
    }

    pub(super) fn save_chat_annotation_edit(&mut self, id: String, cx: &mut Context<Self>) {
        let text = self.selection.edit_input.read(cx).value().to_string();
        match self.selection.annotations.edit_comment(&id, text) {
            Ok(_) => {
                self.selection.editing_id = None;
                cx.notify();
            }
            Err(msg) => self.chat_toast(msg, true, cx),
        }
    }

    fn send_chat_annotations_to_composer(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        let open: Vec<_> = self
            .selection
            .annotations
            .open_items_for(chat_key)
            .into_iter()
            .cloned()
            .collect();
        let feedback = compose_transcript_quotes_feedback(&open);
        if feedback.is_empty() {
            return;
        }
        send_annotations_feedback_to_active_composer(&self.state, feedback, cx);
        let now_ms = now_millis();
        for item in &open {
            self.selection.annotations.resolve(&item.id, now_ms);
        }
        self.selection.panel_collapsed = true;
        self.chat_toast("Added transcript annotations to composer.", false, cx);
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
    let bounds_slot = pane_ref.selection.body_bounds.clone();
    let tracker = canvas(move |bounds, _, _| bounds_slot.set(bounds), |_, _, _, _| {})
        .absolute()
        .inset_0();
    let popover = pane_ref
        .selection
        .composer
        .is_none()
        .then_some(pane_ref.selection.active_selection.as_ref())
        .flatten()
        .filter(|cap| cap.scope == scope && !cap.selected_text.is_empty())
        .map(|cap| render_chat_selection_popover(pane_ref, cap, &chat_key, slot_tag, scope, p, cx));
    let composer_overlay = pane_ref.selection.composer.clone().map(|comp| {
        div()
            .id(SharedString::from(format!("chat-ann-comp-{slot_tag}")))
            .absolute()
            .bottom(px(12.0))
            .right(px(16.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(comp)
    });
    let notes_panel = render_chat_notes_panel(pane_ref, &chat_key, slot_tag, p, cx);
    let scoped = scope_container(
        SharedString::from(format!("chat-scope-{slot_tag}")),
        scope,
        None,
    )
    .size_full()
    .child(scroll_area);
    let body_box = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(tracker)
        .child(scoped)
        .when_some(popover, |d, pop| d.child(pop))
        .when_some(composer_overlay, |d, comp| d.child(comp));
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(body_box)
        .when_some(notes_panel, |col, panel| col.child(panel))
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
    let (ax, ay, vw, vh) = local_anchor(cap, pane_ref.selection.body_bounds.get());
    let anchor = TextSelectionAnchor {
        source: SelectionSource::ChatTranscript,
        target_id: chat_key.to_owned(),
        quote: cap.selected_text.clone(),
        anchor_label: "Transcript".to_owned(),
        anchor_x: ax,
        anchor_y: ay,
    };
    let ent = cx.entity().downgrade();
    let (cap_c, key_c) = (cap.clone(), chat_key.to_owned());
    let (q_a, q_cp) = (cap.selected_text.clone(), cap.selected_text.clone());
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
                quote_selection_to_active_composer(&pane.state, &q_a, None, cx);
                pane.chat_toast("Quoted selection in composer.", false, cx);
                cx.notify();
            }),
            on_copy: on_chat(&ent, move |pane, _, cx| {
                pane.selection.active_selection = None;
                ActiveSelectionScope::clear_scope(scope, cx);
                cx.write_to_clipboard(ClipboardItem::new_string(q_cp.clone()));
                pane.chat_toast("Copied selection.", false, cx);
                cx.notify();
            }),
        },
    )
}

fn render_chat_notes_panel(
    pane_ref: &ChatPane,
    chat_key: &str,
    slot_tag: &str,
    p: &SagePalette,
    cx: &Context<ChatPane>,
) -> Option<AnyElement> {
    let items: Vec<_> = pane_ref
        .selection
        .annotations
        .items_for(chat_key)
        .into_iter()
        .cloned()
        .collect();
    if items.is_empty() {
        return None;
    }
    let ent = cx.entity().downgrade();
    let key_send = chat_key.to_owned();
    let cb = AnnotationPanelCallbacks {
        on_toggle_collapse: on_chat(&ent, |t, _, cx| {
            t.selection.panel_collapsed = !t.selection.panel_collapsed;
            cx.notify();
        }),
        on_toggle_show_resolved: on_chat(&ent, |t, _, cx| {
            t.selection.show_resolved = !t.selection.show_resolved;
            cx.notify();
        }),
        on_toggle_resolve: on_chat_id(&ent, |t, id, _, cx| {
            t.selection.annotations.toggle_resolved(&id, now_millis());
            cx.notify();
        }),
        on_start_edit: on_chat_id(&ent, |t, id, win, cx| {
            if let Some(body) = t.selection.annotations.get(&id).map(|i| i.comment.clone()) {
                t.selection.editing_id = Some(id);
                t.selection.edit_input.update(cx, |inp, cx| {
                    inp.set_value(body, win, cx);
                    inp.focus(win, cx);
                });
                cx.notify();
            }
        }),
        on_save_edit: on_chat_id(&ent, |t, id, _, cx| t.save_chat_annotation_edit(id, cx)),
        on_cancel_edit: on_chat(&ent, |t, _, cx| {
            t.selection.editing_id = None;
            cx.notify();
        }),
        on_delete: on_chat_id(&ent, |t, id, _, cx| {
            t.selection.annotations.delete(&id);
            cx.notify();
        }),
        on_send_to_chat: on_chat(&ent, move |t, _, cx| {
            t.send_chat_annotations_to_composer(&key_send, cx);
        }),
    };
    let panel = render_annotation_panel(
        &AnnotationPanelProps {
            id_prefix: &format!("chat-{slot_tag}"),
            collapsed: pane_ref.selection.panel_collapsed,
            show_resolved: pane_ref.selection.show_resolved,
            annotations: &items,
            editing_id: pane_ref.selection.editing_id.as_deref(),
            edit_input: Some(&pane_ref.selection.edit_input),
        },
        p,
        cb,
    );
    Some(
        div()
            .id(SharedString::from(format!("chat-ann-panel-{slot_tag}")))
            .flex_shrink_0()
            .max_h(px(220.0))
            .overflow_y_scrollbar()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element(),
    )
}
