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

#[cfg(test)]
mod tests {
    use super::{KEPT_ANSWER_TEXT_BYTES, KEPT_ANSWERS_BYTES};
    use crate::intent::user_input::{UserInputAnswers, UserInputRequest};

    fn request() -> UserInputRequest {
        serde_json::from_value(serde_json::json!({"questions": [
            {"id": "framework", "header": "Tests", "question": "Which framework?",
             "options": [{"label": "Vitest", "description": ""}, {"label": "Jest", "description": ""}]},
            {"id": "token", "header": "Token", "question": "API token?", "secret": true},
            {"id": "note", "header": "Note", "question": "Anything else?"}
        ]}))
        .expect("questions")
    }

    fn answers(value: serde_json::Value) -> UserInputAnswers {
        serde_json::from_value(value).expect("answers")
    }

    #[test]
    fn a_secret_answer_is_never_kept_and_a_plain_one_round_trips() {
        let sent = answers(serde_json::json!([
            {"questionId": "framework", "selectedOption": "Vitest"},
            {"questionId": "token", "text": "s3cret-value"},
            {"questionId": "note", "text": "run the slow suite too"}
        ]));
        let kept = request().kept_answers(&sent).expect("kept");
        let stored = serde_json::to_string(&kept).unwrap();
        assert!(!stored.contains("s3cret"), "{stored}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
            serde_json::json!([
                {"questionId": "framework", "selectedOption": "Vitest"},
                {"questionId": "note", "text": "run the slow suite too"}
            ])
        );
        assert_eq!(
            serde_json::from_str::<UserInputAnswers>(&stored).unwrap(),
            kept
        );
        let only_secret = answers(serde_json::json!([{"questionId": "token", "text": "x"}]));
        assert_eq!(request().kept_answers(&only_secret), None);
    }

    #[test]
    fn kept_answers_stay_within_their_bounds() {
        let long = "x".repeat(KEPT_ANSWER_TEXT_BYTES + 1);
        let sent = answers(serde_json::json!([
            {"questionId": "framework", "selectedOption": "Jest", "text": long},
            {"questionId": "note", "text": "y".repeat(KEPT_ANSWER_TEXT_BYTES)}
        ]));
        let kept = request().kept_answers(&sent).expect("kept");
        assert_eq!(kept.as_slice()[0].text, None);
        assert_eq!(
            kept.as_slice()[1]
                .text
                .as_ref()
                .map(|text| text.as_str().len()),
            Some(KEPT_ANSWER_TEXT_BYTES)
        );
        assert!(serde_json::to_vec(&kept).unwrap().len() <= KEPT_ANSWERS_BYTES);
    }
}
