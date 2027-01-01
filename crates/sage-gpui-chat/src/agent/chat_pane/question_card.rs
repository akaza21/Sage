use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::intent::user_input::{UserInputQuestion, UserInputRequest};
use sage_acp_protocol::permissions::PermissionDecision;

use super::ChatPane;
pub use super::approval::{RequestAnswerError, build_user_input_answers};
use super::approval::{
    choice_replaces_text, resolve_permission_clearing, text_replaces_choice, texts_to_send,
};
use super::approval_ui::{pending_question, pending_question_for_chat, render_question_url_row};
use super::request_answers::{Offer, one_step_question};
use super::request_frame::{
    RequestFrame, action_row, answer_button, answer_row, deny_button, offered_answers, text_field,
};
use crate::requests::tick;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{Named as _, words};

impl ChatPane {
    pub(super) fn submit_pending_question_answer(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((req, target)) = self.drawn_request(cx).and_then(pending_question) else {
            return false;
        };
        let texts = self.question_texts(&req, cx);
        match build_user_input_answers(&req, &self.question_choices, &texts) {
            Ok(answers) => {
                if let Some(url) = &req.url
                    && req.questions.as_slice().is_empty()
                {
                    cx.open_url(url.url.as_str());
                }
                resolve_permission_clearing(
                    &self.state,
                    &target,
                    PermissionDecision::Answer(answers),
                    None,
                    self.question_inputs.values().cloned().collect(),
                    win,
                    cx,
                );
            }
            Err(missing) => {
                self.answering.missing_answer = Some(missing.to_string());
                cx.notify();
            }
        }
        true
    }

    pub(super) fn question_texts(
        &self,
        request: &UserInputRequest,
        cx: &App,
    ) -> HashMap<String, String> {
        let typed = self.question_inputs.iter();
        let typed = typed.map(|(id, input)| (id.clone(), input.read(cx).value().to_string()));
        texts_to_send(request, &self.question_choices, typed.collect())
    }

    pub(super) fn sync_question_inputs(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.question_inputs.clear();
        self.question_input_subs.clear();
        let Some((req, _)) = pending_question_for_chat(self.state.read(cx), chat_id) else {
            return;
        };
        let questions = req.questions.as_slice().iter();
        for q in questions.filter(|question| question.admits_text()) {
            let placeholder = if q.options.is_some() {
                "Other answer…"
            } else {
                "Type your answer…"
            };
            let inp = cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(placeholder);
                input.set_masked(q.secret, window, cx);
                if let Some(initial) = &q.initial_text {
                    input.set_value(initial.as_str().to_owned(), window, cx);
                }
                input
            });
            let (id, replaces) = (q.id.as_str().to_owned(), text_replaces_choice(q));
            let sub = cx.subscribe_in(&inp, window, move |this, typed, ev, win, cx| match ev {
                InputEvent::Change => {
                    this.answering.missing_answer = None;
                    if replaces && !typed.read(cx).value().trim().is_empty() {
                        this.question_choices.remove(&id);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.submit_pending_question_answer(win, cx);
                }
                _ => {}
            });
            self.question_inputs.insert(q.id.as_str().to_owned(), inp);
            self.question_input_subs.push(sub);
        }
    }
}

const SHORT_ANSWERS: usize = 6;

pub(super) fn render_question_card(
    frame: RequestFrame<'_>,
    request: &UserInputRequest,
    offer: &Offer,
    reason: Option<AnyElement>,
    sending: bool,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let (pane, pane_ref) = (frame.pane, frame.pane_ref);
    let slot_tag = pane_ref.slot.tag();
    let single = one_step_question(request);
    let header = single.map_or("", |question| question.header.as_str().trim());
    let asked = single.map_or("", |question| question.question.as_str().trim());
    let question = [asked, header, &frame.question, "Question from agent"]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_default()
        .to_owned();
    let note = if header == question { "" } else { header }.to_owned();

    let mut parts = v_flex().gap(px(10.0));
    if let Some(url) = &request.url {
        parts = parts.child(render_question_url_row(slot_tag, &frame.id, url, palette));
    }
    let field = single.and(pane_ref.reply_field(true));
    let typed = field.is_some_and(|field| !field.read(cx).value().trim().is_empty());
    let answers = (!offer.choices.is_empty())
        .then(|| offered_answers(offer, pane, pane_ref, typed, sending, palette));
    let short = field.is_none()
        && offer.choices.len() <= SHORT_ANSWERS
        && offer.choices.iter().all(|choice| choice.detail.is_empty());
    let (beside, above) = if short {
        (answers, None)
    } else {
        (None, answers)
    };
    let several = request.questions.as_slice().iter().enumerate();
    let several = several.filter(|_| single.is_none());
    parts =
        parts.children(several.map(|(index, question)| {
            render_one_of_several(index, question, pane, pane_ref, palette)
        }));
    let has_parts = request.url.is_some() || single.is_none() || above.is_some();
    let parts = has_parts.then(|| {
        let scroll = &pane_ref.answering.scroll;
        v_flex()
            .relative()
            .mr(px(-12.0))
            .max_h(px(360.0))
            .min_h(px(36.0))
            .child(
                div()
                    .id("request-parts")
                    .min_h_0()
                    .pr(px(12.0))
                    .track_scroll(scroll)
                    .overflow_y_scroll()
                    .child(parts.children(above)),
            )
            .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
            .into_any_element()
    });

    let field = field.map(|field| {
        text_field(field, false, palette)
            .debug_selector(|| "q-reply".into())
            .when(typed, |field| field.border_color(palette.accent))
    });
    let id = format!("q-deny-{slot_tag}");
    let dismiss = deny_button(id, "Dismiss", pane, offer, palette);
    let submit = (typed || offer.choices.is_empty()).then(|| {
        let label = if request.url.is_some() && request.questions.as_slice().is_empty() {
            "Open link"
        } else {
            "Submit answer"
        };
        let pane = pane.clone();
        answer_button(format!("q-submit-{slot_tag}"), label, "", true, palette).on_click(
            move |_, window, cx| {
                cx.stop_propagation();
                pane.update(cx, |pane, cx| {
                    if !pane.too_soon_to_answer(cx) {
                        pane.submit_pending_question_answer(window, cx);
                    }
                });
            },
        )
    });
    let missing = pane_ref.answering.missing_answer.clone().map(|missing| {
        words(12.5, palette.danger, missing)
            .named(format!("q-missing-{slot_tag}"))
            .role(Role::Alert)
            .into_any_element()
    });
    let leading = field.or(beside);
    let (beside, missing) = match leading {
        None => (missing.map(|missing| div().child(missing)), None),
        leading => (leading, missing),
    };
    let actions = action_row(beside, dismiss, submit, sending, palette);
    RequestFrame {
        selector: "perm-card-question",
        question,
        note,
        ..frame
    }
    .render(
        reason
            .into_iter()
            .chain(parts)
            .chain(missing)
            .chain([actions]),
        palette,
    )
}

fn render_one_of_several(
    index: usize,
    question: &UserInputQuestion,
    pane: &Entity<ChatPane>,
    pane_ref: &ChatPane,
    palette: &SagePalette,
) -> Div {
    let slot_tag = pane_ref.slot.tag();
    let picked = pane_ref.question_choices.get(question.id.as_str());
    let options = question
        .options
        .iter()
        .flat_map(|options| options.as_slice());
    let options = options.enumerate().map(|(option_index, option)| {
        let label = option.label.as_str();
        let is_picked = picked.is_some_and(|picked| picked.iter().any(|p| p == label));
        let (pane, id) = (pane.clone(), question.id.as_str().to_owned());
        let (picks, many) = (label.to_owned(), question.multi_select);
        answer_button(
            format!("q-opt-{slot_tag}-{index}-{option_index}"),
            label,
            option.description.as_str().trim(),
            false,
            palette,
        )
        .aria_toggled(is_picked.into())
        .when(is_picked, |button| {
            button
                .border_color(palette.accent)
                .child(tick(false, palette))
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            pane.update(cx, |pane, cx| {
                pane.answering.missing_answer = None;
                let picked = pane.question_choices.entry(id.clone()).or_default();
                if let Some(at) = picked.iter().position(|p| p == &picks).filter(|_| many) {
                    picked.remove(at);
                } else {
                    if !many {
                        picked.clear();
                    }
                    picked.push(picks.clone());
                }
                cx.notify();
            });
        })
    });
    let (header, text) = (question.header.as_str(), question.question.as_str());
    let input = pane_ref.question_inputs.get(question.id.as_str());
    v_flex()
        .flex_shrink_0()
        .gap(px(6.0))
        .when(!header.trim().is_empty(), |column| {
            column.child(words(12.0, palette.text_secondary, header.to_owned()).font_medium())
        })
        .when(!text.trim().is_empty(), |column| {
            column.child(words(13.0, palette.text_primary, text.to_owned()))
        })
        .when(question.options.is_some(), |column| {
            column.child(answer_row().children(options))
        })
        .children(input.map(|input| {
            let unsent = choice_replaces_text(question, &pane_ref.question_choices);
            h_flex()
                .when(unsent, |field| field.opacity(0.5))
                .child(text_field(input, question.secret, palette))
        }))
}
