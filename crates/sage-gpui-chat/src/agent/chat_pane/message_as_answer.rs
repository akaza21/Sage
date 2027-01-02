use gpui::{App, Context};
use sage_acp_protocol::intent::user_input::UserInputAnswers;
use sage_acp_protocol::permissions::PermissionDecision;

use super::ChatPane;
use super::approval::build_user_input_answers;
use super::approval_ui::pending_question;
use sage_gpui_core::state::PermissionTarget;

impl ChatPane {
    pub(in crate::agent) fn answers_with(
        &self,
        message: &str,
        cx: &App,
    ) -> Option<(PermissionTarget, UserInputAnswers)> {
        let open = self.drawn_request(cx)?;
        let (request, target) = pending_question(open).filter(|_| !open.is_question_left_open())?;
        let mut texts = self.question_texts(&request, cx);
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
        let asked = asked.filter(|question| !question.secret)?;
        texts.insert(asked.id.as_str().to_owned(), message.to_owned());
        let answers = build_user_input_answers(&request, &self.question_choices, &texts).ok()?;
        let mut given = answers.as_slice().iter();
        given
            .any(|answer| answer.question_id == asked.id && answer.text.is_some())
            .then_some((target, answers))
    }

    pub(in crate::agent) fn answer_question_with(
        &mut self,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((target, answers)) = self.answers_with(message, cx) else {
            return false;
        };
        if self.too_soon_to_answer(cx) {
            return false;
        }
        let Some(accepted) = self.state.update(cx, |state, cx| {
            state.answer_request(&target, PermissionDecision::Answer(answers), None, cx)
        }) else {
            return false;
        };
        let (state, message) = (self.state.clone(), message.to_owned());
        cx.spawn(async move |_, cx| {
            if accepted.await != Ok(true) {
                state.update(cx, |state, cx| {
                    let (project, chat) = (
                        target.owner.project_id.as_str(),
                        target.owner.chat_id.as_str(),
                    );
                    state.reply_to_thread(project, chat, message, cx);
                });
            }
        })
        .detach();
        true
    }
}
