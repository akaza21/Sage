use serde_json::{Value, json};

use crate::elicitation_form;
use sage_acp_protocol::intent::{
    NormalizedPayload,
    user_input::{UserInputAnswers, UserInputRequest},
};

pub const ELICITATION_CREATE: &str = "elicitation/create";

pub fn client_capability() -> Value {
    json!({"form": {}, "url": {}})
}

#[derive(Debug, PartialEq)]
pub enum Elicitation {
    Ask {
        payload: Box<NormalizedPayload>,
        form: Box<UserInputRequest>,
    },
    Reply(Value),
}

pub fn admit(params: &Value, session_id: &str, turn_running: bool) -> Elicitation {
    if !turn_running || params.get("sessionId").and_then(Value::as_str) != Some(session_id) {
        return Elicitation::Reply(refused(false));
    }
    let request = match params.get("mode").and_then(Value::as_str) {
        Some("form") => params
            .get("requestedSchema")
            .and_then(elicitation_form::form_request),
        Some("url") => params
            .get("url")
            .and_then(Value::as_str)
            .and_then(elicitation_form::url_request),
        _ => None,
    };
    let message = params.get("message").and_then(Value::as_str);
    let asked = request.and_then(|request| {
        let summary = if request.url.is_some() {
            "Open a link to continue"
        } else {
            "Answer the agent's questions"
        };
        let payload = elicitation_form::question_payload(summary, message, request.clone())?;
        Some(Elicitation::Ask {
            payload: Box::new(payload),
            form: Box::new(request),
        })
    });
    asked.unwrap_or_else(|| Elicitation::Reply(refused(true)))
}

pub fn accepted(form: &UserInputRequest, answers: &UserInputAnswers) -> Value {
    if form.url.is_some() {
        json!({"action": "accept"})
    } else {
        json!({"action": "accept", "content": form.content(answers)})
    }
}

pub fn refused(declined: bool) -> Value {
    json!({"action": if declined { "decline" } else { "cancel" }})
}

#[cfg(test)]
mod tests;
