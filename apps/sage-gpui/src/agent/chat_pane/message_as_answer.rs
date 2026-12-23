use gpui::Context;
use sage_acp_protocol::permissions::PermissionDecision;

use super::ChatPane;
use super::approval::build_user_input_answers;
use super::approval_ui::pending_question_for_chat;
use crate::agent::resolve_slot_chat_id;

impl ChatPane {
    pub(in crate::agent) fn answer_question_with(
        &mut self,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        let chat_id = resolve_slot_chat_id(state, self.slot);
        let Some((request, target)) = pending_question_for_chat(state, chat_id.as_deref()) else {
            return false;
        };
        let mut texts = self.question_texts(cx);
        let questions = request.questions.as_slice();
        let unanswered = questions.iter().find(|question| {
            let id = question.id.as_str();
            self.question_choices.get(id).is_none_or(Vec::is_empty)
                && texts.get(id).is_none_or(|text| text.trim().is_empty())
        });
        let asked = match questions {
            [only] => Some(only),
            _ => unanswered,
        };
        let Some(asked) = asked.filter(|question| !question.secret) else {
            return false;
        };
        if self.too_soon_to_answer(cx) {
            return false;
        }
        texts.insert(asked.id.as_str().to_owned(), message.to_owned());
        let Some(answers) = build_user_input_answers(&request, &self.question_choices, &texts)
            .ok()
            .filter(|answers| {
                (answers.as_slice().iter())
                    .any(|answer| answer.question_id == asked.id && answer.text.is_some())
            })
        else {
            return false;
        };
        let Some(accepted) = self.state.update(cx, |state, cx| {
            state.answer_request(&target, PermissionDecision::Answer(answers), None, cx)
        }) else {
            return false;
        };
        let (state, message) = (self.state.clone(), message.to_owned());
        cx.spawn(async move |_, cx| {
            if accepted.await != Ok(true) {
                state.update(cx, |state, cx| {
                    let (project, chat) = (target.project_id.as_str(), target.chat_id.as_str());
                    state.send_after_answer(project, chat, message, cx);
                });
            }
        })
        .detach();
        true
    }
}
