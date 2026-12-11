//! The answers Sage keeps with a settled question request, so the transcript
//! can show what the user chose. A secret question's answer is never kept,
//! and what is kept is bounded per answer and per request.

use super::{UserInputAnswer, UserInputAnswers, UserInputRequest};

/// Longest free-text answer kept, in UTF-8 bytes. Longer text is not kept
/// (an option the answer also chose still is); it is never cut.
pub const KEPT_ANSWER_TEXT_BYTES: usize = 1024;
/// Most serialized bytes of kept answers for one request. Answers past it
/// are not kept, in question order.
pub const KEPT_ANSWERS_BYTES: usize = 4096;

impl UserInputRequest {
    /// The answers to keep with this request: those to questions it asked
    /// that are not secret, within the bounds above. `None` keeps nothing.
    pub fn kept_answers(&self, answers: &UserInputAnswers) -> Option<UserInputAnswers> {
        let mut kept: Vec<UserInputAnswer> = Vec::new();
        let mut used = 2;
        for answer in answers.as_slice() {
            let Some(question) = self
                .questions
                .as_slice()
                .iter()
                .find(|question| question.id == answer.question_id)
            else {
                continue;
            };
            if question.secret {
                continue;
            }
            let mut answer = answer.clone();
            if answer
                .text
                .as_ref()
                .is_some_and(|text| text.as_str().len() > KEPT_ANSWER_TEXT_BYTES)
            {
                answer.text = None;
            }
            if answer.text.is_none()
                && answer.selected_option.is_none()
                && answer.selected_options.is_none()
            {
                continue;
            }
            let bytes = serde_json::to_vec(&answer).ok()?.len() + 1;
            if used + bytes > KEPT_ANSWERS_BYTES {
                break;
            }
            used += bytes;
            kept.push(answer);
        }
        if kept.is_empty() {
            return None;
        }
        UserInputAnswers::new(kept).ok()
    }
}
