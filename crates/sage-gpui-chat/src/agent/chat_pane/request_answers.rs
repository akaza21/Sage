use gpui::{App, Context, Entity, KeyDownEvent, ScrollHandle, Task, Window};
use gpui_component::input::InputState;
use sage_acp_protocol::intent::user_input::{UserInputQuestion, UserInputRequest};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use super::approval::{
    build_approval_options_for_request, deny_and_send_alternative, hides_part,
    is_plan_approval_card, resolve_permission, shown_request,
};
use super::summary_box::SummaryBox;
use crate::agent::resolve_slot_chat_id;
use crate::requests::{
    RequestChoice, allows, answer_tick, lasts, offered, question_choices, single_question,
};
use sage_gpui_core::state::PermissionTarget;

#[derive(Default)]
pub(super) struct Answering {
    pub(super) selected: Option<(usize, bool)>,
    pub(super) picked: Option<Task<()>>,
    pub(super) summary: SummaryBox,
    pub(super) scroll: ScrollHandle,
    pub(super) missing_answer: Option<String>,
}

impl Answering {
    pub(super) fn selected(&self, offer: &Offer, offered: usize) -> usize {
        let hides_text = self.summary.hides_text();
        self.selected
            .filter(|(_, hid_text)| *hid_text == hides_text)
            .map_or(offer.suggested, |(index, _)| index)
            .min(offered.saturating_sub(1))
    }
}

pub(super) struct Offer {
    pub(super) target: PermissionTarget,
    pub(super) choices: Vec<RequestChoice>,
    pub(super) asks_question: bool,
    hidden: bool,
    suggested: usize,
}

impl Offer {
    pub(super) fn of(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            summary,
            category,
            offered_option_kinds,
            always_allow_scopes,
            user_input,
            is_plan_approval,
            ..
        } = &item.content
        else {
            return None;
        };
        let asked = user_input
            .as_deref()
            .filter(|input| !input.is_confirmation());
        let options = build_approval_options_for_request(
            offered_option_kinds.as_ref().map(|kinds| kinds.as_slice()),
            always_allow_scopes.as_slice(),
            *is_plan_approval,
        );
        let hidden = hides_part(summary.as_str(), *category);
        let is_plan = is_plan_approval_card(*is_plan_approval, summary.as_str());
        let suggested = if hidden && !is_plan {
            options.len() - 1
        } else {
            0
        };
        let choices = match asked {
            Some(input) => one_step_question(input)
                .map(|question| question_choices(input, question))
                .unwrap_or_default(),
            None => options.into_iter().map(RequestChoice::from).collect(),
        };
        Some(Self {
            target: PermissionTarget::of_listed(item)?,
            choices,
            asks_question: asked.is_some(),
            hidden,
            suggested,
        })
    }

    pub(super) fn waits_for_enter(&self, decision: &PermissionDecision) -> bool {
        lasts(decision) || allows(decision) && self.hidden
    }
}

pub(super) fn one_step_question(input: &UserInputRequest) -> Option<&UserInputQuestion> {
    single_question(input)
        .filter(|question| !question.optional && question.other_answer_id.is_none())
}

impl ChatPane {
    pub(super) fn drawn_request<'a>(&self, cx: &'a App) -> Option<&'a ItemProjection> {
        let state = self.state.read(cx);
        let chat_id = resolve_slot_chat_id(state, self.slot)?;
        let open = shown_request(state, &chat_id);
        open.filter(|item| self.last_approval_request_id.as_deref() == Some(item.id.as_str()))
    }

    fn offer(&self, cx: &App) -> Option<Offer> {
        self.drawn_request(cx).and_then(Offer::of)
    }

    pub(super) fn reply_field(&self, asks_question: bool) -> Option<&Entity<InputState>> {
        match self.question_inputs.len() {
            _ if !asks_question => Some(&self.approval_input),
            1 => self.question_inputs.values().next(),
            _ => None,
        }
    }

    pub(super) fn show_all(&mut self, cx: &mut Context<Self>) {
        self.answering.summary.show_all();
        self.answering.picked = None;
        self.approval_shown_at = cx.background_executor().now();
        cx.notify();
    }

    pub(super) fn choose(
        &mut self,
        index: usize,
        by_number: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(offer) = self.offer(cx) else {
            return;
        };
        let hides_text = self.answering.summary.hides_text();
        let Some(choice) = offered(&offer.choices, hides_text).nth(index) else {
            return;
        };
        let typing = by_number && !self.state.read(cx).open_requests.numbers.counts();
        let picking = by_number && self.answering.picked.is_some();
        if picking || typing || self.too_soon_to_answer(cx) {
            return;
        }
        let Some(choice) = choice else {
            return self.show_all(cx);
        };
        if choice.decision == PermissionDecision::DENY
            && !offer.asks_question
            && !self.approval_input.read(cx).value().trim().is_empty()
        {
            let reply = &self.approval_input;
            return deny_and_send_alternative(&self.state, &offer.target, reply, window, cx);
        }
        self.select(index, &offer, window, cx);
        let decision = choice.decision.clone();
        if !by_number {
            self.answering.picked = None;
            return resolve_permission(&self.state, &offer.target, decision, cx);
        }
        if offer.waits_for_enter(&decision) {
            return;
        }
        let tick = answer_tick(by_number, cx);
        self.answering.picked = Some(cx.spawn(async move |pane, cx| {
            cx.background_executor().timer(tick).await;
            let _ = pane.update(cx, |pane, cx| {
                pane.answering.picked = None;
                cx.notify();
                if !pane.state.read(cx).open_requests.numbers.typed_over() {
                    resolve_permission(&pane.state, &offer.target, decision, cx);
                }
            });
        }));
    }

    fn select(&mut self, index: usize, offer: &Offer, window: &mut Window, cx: &mut Context<Self>) {
        self.answering.selected = Some((index, self.answering.summary.hides_text()));
        if !offer.asks_question {
            self.return_reply(window, cx);
        } else if let Some(field) = self.reply_field(true).cloned() {
            field.update(cx, |field, cx| {
                if !field.value().is_empty() {
                    field.set_value("", window, cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn return_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.approval_input.read(cx).value().trim().to_owned();
        let Some(chat_id) = self.last_chat_id.clone().filter(|_| !text.is_empty()) else {
            return;
        };
        self.approval_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.state
            .update(cx, |s, cx| s.return_typed_text(chat_id, text, cx));
    }

    pub(super) fn request_card_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(offer) = self.offer(cx) else {
            return false;
        };
        let field = self.reply_field(offer.asks_question).cloned();
        if let Some(field) = &field
            && self.write_refusal(field, event, window, cx)
        {
            return true;
        }
        let key = event.keystroke.key.as_str();
        if event.is_held || event.keystroke.modifiers.modified() {
            return false;
        }
        let hides_text = self.answering.summary.hides_text();
        let choices: Vec<_> = offered(&offer.choices, hides_text).collect();
        let last = choices.len().saturating_sub(1);
        let selected = self.answering.selected(&offer, choices.len());
        let number = key.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        match (key, number) {
            (_, Some(index)) if index < choices.len() => {
                self.choose(index, true, window, cx);
            }
            (_, Some(index)) if index == choices.len() => {
                if self.too_soon_to_answer(cx) {
                    return true;
                }
                let Some(field) = field else {
                    return false;
                };
                field.update(cx, |field, cx| field.focus(window, cx));
            }
            _ if self.answering.picked.is_some() || self.too_soon_to_answer(cx) => return false,
            ("up" | "left", _) => self.select(selected.saturating_sub(1), &offer, window, cx),
            ("down" | "right", _) => {
                self.select((selected + 1).min(last), &offer, window, cx);
            }
            ("enter", _) => {
                let replies = field.filter(|field| !field.read(cx).value().trim().is_empty());
                match (replies, choices.get(selected)) {
                    (Some(_), _) if offer.asks_question => {
                        self.submit_pending_question_answer(window, cx);
                    }
                    (Some(field), _) => {
                        deny_and_send_alternative(&self.state, &offer.target, &field, window, cx);
                    }
                    (None, Some(None)) => self.show_all(cx),
                    (None, Some(Some(choice))) => {
                        let decision = choice.decision.clone();
                        resolve_permission(&self.state, &offer.target, decision, cx);
                    }
                    (None, None) => return false,
                }
            }
            _ => return false,
        }
        true
    }
}
