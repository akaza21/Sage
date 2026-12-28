use std::time::Duration;

use gpui::{App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, Keystroke, Window};
use gpui_component::input::{InputState, Paste};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use super::approval::{latest_pending_permission_item, shown_request};
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use crate::browser::BROWSER_PAGE_KEY_CONTEXT;
use crate::state::LoadedChat;

const IGNORE_KEYS: Duration = Duration::from_millis(350);

impl ChatPane {
    pub(super) fn sync_pending_approval_state(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let loaded = chat_id.and_then(|id| state.chat_pages.get(id));
        let pending_approval_id = chat_id
            .and_then(|id| shown_request(state, id))
            .map(|item| item.id.as_str().to_owned());
        if self.last_approval_request_id != pending_approval_id {
            let still_unanswered = loaded
                .zip(self.last_approval_request_id.as_deref())
                .is_some_and(|(loaded, last)| request_still_unanswered(loaded, last));
            self.answering.picked = None;
            self.answering.missing_answer = None;
            let has_new = pending_approval_id.is_some();
            self.approval_shown_at = cx.background_executor().now();
            let own_field_is_empty = self.own_field_is_empty(window, cx);
            let was_answering = !still_unanswered && self.is_typing_an_answer(window, cx);
            let came_from_card = self.card_has_keyboard(window, cx);
            let may_take_keyboard = self.slot != ChatSlot::Editor || self.has_keyboard(window, cx);
            let left_without_card = !has_new
                && if still_unanswered {
                    self.approval_focus.is_focused(window)
                } else {
                    self.card_has_keyboard(window, cx)
                };
            if left_without_card || was_answering {
                window.focus(&self.composer_focus(cx), cx);
            }
            if still_unanswered {
                self.last_approval_request_id =
                    pending_approval_id.or(self.last_approval_request_id.take());
            } else {
                self.last_approval_request_id = pending_approval_id;
                self.approval_focus = cx.focus_handle();
                self.answering.selected = None;
                self.answering.summary = Default::default();
                self.answering.scroll = Default::default();
                self.question_choices.clear();
                self.approval_input
                    .update(cx, |inp, cx| inp.set_value("", window, cx));
                self.sync_question_inputs(chat_id, window, cx);
            }
            if has_new
                && may_take_keyboard
                && !self.state.read(cx).is_covered()
                && self.question_inputs.is_empty()
            {
                cx.defer_in(window, move |pane, window, cx| {
                    let writing = was_answering
                        || in_a_field(window)
                        || pane.composer.read(cx).is_dictating_slot(cx)
                        || (!came_from_card && pane.has_draft(cx));
                    if own_field_is_empty || !writing {
                        window.focus(&pane.approval_focus, cx);
                    }
                });
            }
        }
    }

    pub(crate) fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).textarea_focus_handle(cx)
    }

    pub(crate) fn request_focus(
        &mut self,
        left: Option<&FocusHandle>,
        cx: &App,
    ) -> Option<FocusHandle> {
        self.drawn_request(cx)?;
        if self.has_draft(cx) {
            let left_the_card = left == Some(&self.approval_focus);
            return left_the_card.then(|| self.composer_focus(cx));
        }
        self.approval_shown_at = cx.background_executor().now();
        (self.question_inputs.is_empty()).then(|| self.approval_focus.clone())
    }

    pub(crate) fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.composer_focus(cx).contains_focused(window, cx) || self.card_has_keyboard(window, cx)
    }

    fn card_has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.answer_fields()
            .map(|input| input.focus_handle(cx))
            .chain([self.approval_focus.clone()])
            .any(|focus| focus.contains_focused(window, cx))
    }

    fn has_draft(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        resolve_slot_chat_id(state, self.slot).is_some_and(|chat| state.holds_unsent_content(&chat))
    }

    fn own_field_is_empty(&self, window: &Window, cx: &App) -> bool {
        self.composer_focus(cx).is_focused(window) && !self.has_draft(cx)
            || self.answer_fields().any(|input| {
                input.focus_handle(cx).is_focused(window) && input.read(cx).value().is_empty()
            })
    }

    fn is_typing_an_answer(&self, window: &Window, cx: &App) -> bool {
        self.answer_fields().any(|input| {
            input.focus_handle(cx).is_focused(window) && !input.read(cx).value().is_empty()
        })
    }

    fn answer_fields(&self) -> impl Iterator<Item = &Entity<InputState>> {
        std::iter::once(&self.approval_input).chain(self.question_inputs.values())
    }

    pub(super) fn too_soon_to_answer(&mut self, cx: &App) -> bool {
        let now = cx.background_executor().now();
        let too_soon = now.saturating_duration_since(self.approval_shown_at) < IGNORE_KEYS;
        if too_soon {
            self.approval_shown_at = now;
        }
        too_soon
    }

    pub(super) fn write_refusal(
        &mut self,
        field: &Entity<InputState>,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        let pasted = keystroke.modifiers.secondary(cx) && keystroke.key == "v";
        let words = typed_words(keystroke).filter(|_| !event.is_held);
        if words.is_none() && !pasted {
            return false;
        }
        field.update(cx, |input, cx| {
            input.focus(window, cx);
            if let Some(words) = words {
                input.insert(words.to_owned(), window, cx);
            }
        });
        if pasted {
            window.dispatch_action(Box::new(Paste), cx);
        }
        true
    }
}

fn in_a_field(window: &Window) -> bool {
    window.context_stack().iter().any(|context| {
        ["Input", "Terminal", BROWSER_PAGE_KEY_CONTEXT]
            .iter()
            .any(|field| context.contains(field))
    })
}

fn typed_words(keystroke: &Keystroke) -> Option<&str> {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    keystroke.key_char.as_deref().filter(|text| {
        !text.is_empty()
            && !text
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c.is_ascii_digit())
    })
}

fn request_still_unanswered(loaded: &LoadedChat, item_id: &str) -> bool {
    let turns = loaded.page.turns.as_slice().iter();
    let Some(last) = turns
        .flat_map(|turn| turn.items.as_slice())
        .find(|item| item.id.as_str() == item_id)
    else {
        return false;
    };
    let ItemContent::PermissionRequest { state, .. } = &last.content else {
        return false;
    };
    matches!(
        state,
        ServerRequestState::Received | ServerRequestState::Asked | ServerRequestState::Cancelled
    ) && latest_pending_permission_item(loaded).is_none_or(|open| asked(last) == asked(open))
}

fn asked(item: &ItemProjection) -> Option<impl PartialEq + '_> {
    let ItemContent::PermissionRequest {
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        category,
        user_input,
        ..
    } = &item.content
    else {
        return None;
    };
    Some((
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        category,
        user_input,
    ))
}
