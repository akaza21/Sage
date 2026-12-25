use serde_json::{Map, Value, json};

use sage_acp_core::question_payload;
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::user_input::{UserInputOption, UserInputQuestion, UserInputRequest},
};

use super::super::{
    IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{identity, sanitize, text},
};
use super::{
    ASYNC_USER_INPUT_TOOL, CodexAdapter, PendingServerRequest, USER_INPUT_METHOD,
    project_server_request, reply,
};

const ASYNC_OPTIONS_MAX: usize = 32;
const SUMMARY: &str = "Answer the agent's questions";

pub(super) fn request(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    let thread = text(params, "threadId", 512)?;
    let turn = text(params, "turnId", 512)?;
    let item = text(params, "itemId", 512)?;
    let bytes = reply(id, "result", json!({"answers": {}}))?;
    let Some(turn) = adapter.turn_that_asks(thread, turn).map_err(identity)? else {
        return Ok(IncomingEvent::HostToolReply { bytes }.into());
    };
    let payload = parse(params).and_then(|request| question_payload(SUMMARY, None, request));
    let Some(payload) = payload else {
        record_unprojected(USER_INPUT_METHOD);
        return Ok(IncomingEvent::HostToolReply { bytes }.into());
    };
    project_server_request(
        adapter,
        PendingServerRequest {
            object,
            method: USER_INPUT_METHOD,
            turn: &turn,
            item,
            bytes,
            payload,
            form: None,
            requested_permissions: None,
        },
    )
}

pub(in crate::incoming) fn asked_in_message(
    adapter: &mut CodexAdapter,
    turn: &str,
    item: &str,
    questions: &Value,
) -> Result<Vec<IncomingEvent>, IngressError> {
    let asked = json!({"id": item, "questions": questions});
    let Some((object, request)) = asked.as_object().zip(async_questions(questions)) else {
        return Ok(Vec::new());
    };
    let Some(payload) = question_payload(SUMMARY, None, request.clone()) else {
        return Ok(Vec::new());
    };
    let asked = project_server_request(
        adapter,
        PendingServerRequest {
            object,
            method: ASYNC_USER_INPUT_TOOL,
            turn,
            item,
            bytes: Vec::new(),
            payload,
            form: Some(Box::new(request)),
            requested_permissions: None,
        },
    )?;
    Ok(match asked {
        IngressDisposition::Events(events) => events,
        _ => Vec::new(),
    })
}

fn async_questions(questions: &Value) -> Option<UserInputRequest> {
    let questions = questions.as_array()?.iter().enumerate();
    let questions = questions.map(|(index, question)| {
        let options = question.get("options").and_then(Value::as_array);
        let options = options.into_iter().flatten();
        let options =
            options.filter(|label| label.as_str().is_some_and(|label| label.len() <= 256));
        let options = options
            .take(ASYNC_OPTIONS_MAX)
            .map(|label| json!({"label": label, "description": ""}));
        json!({
            "id": index.to_string(),
            "header": "",
            "question": question["title"],
            "isOther": true,
            "options": options.collect::<Vec<_>>(),
        })
    });
    parse(json!({"questions": questions.collect::<Vec<_>>()}).as_object()?)
}

fn parse(params: &Map<String, Value>) -> Option<UserInputRequest> {
    let questions = params
        .get("questions")?
        .as_array()?
        .iter()
        .map(question)
        .collect::<Option<Vec<_>>>()?;
    let repeats_an_id = questions.iter().enumerate().any(|(index, question)| {
        questions[..index]
            .iter()
            .any(|earlier| earlier.id.as_str() == question.id.as_str())
    });
    if questions.is_empty() || repeats_an_id {
        return None;
    }
    if !params
        .get("isBlocking")
        .is_none_or(|value| value.is_null() || value.is_boolean())
    {
        return None;
    }
    let auto_resolution_ms = match params.get("autoResolutionMs") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_u64()?),
    };
    Some(UserInputRequest {
        questions: BoundedVec::new("userInputQuestions", questions).ok()?,
        auto_resolution_ms,
        url: None,
    })
}

fn question(value: &Value) -> Option<UserInputQuestion> {
    let value = value.as_object()?;
    let options = match value.get("options") {
        None | Some(Value::Null) => None,
        Some(Value::Array(options)) if options.is_empty() => None,
        Some(options) => Some(
            BoundedVec::new(
                "userInputOptions",
                options
                    .as_array()?
                    .iter()
                    .map(option)
                    .collect::<Option<Vec<_>>>()?,
            )
            .ok()?,
        ),
    };
    Some(UserInputQuestion {
        options,
        allows_other: flag(value, "isOther")?,
        secret: flag(value, "isSecret")?,
        ..UserInputQuestion::text(
            RequiredText::new("userInputQuestionId", string(value, "id")?).ok()?,
            SafeText::new("userInputHeader", sanitize(string(value, "header")?)).ok()?,
            SafeText::new("userInputQuestion", sanitize(string(value, "question")?)).ok()?,
        )
    })
}

fn option(value: &Value) -> Option<UserInputOption> {
    let value = value.as_object()?;
    Some(UserInputOption {
        label: RequiredText::new("userInputOptionLabel", string(value, "label")?).ok()?,
        description: SafeText::new(
            "userInputOptionDescription",
            sanitize(string(value, "description")?),
        )
        .ok()?,
        value: None,
    })
}

fn string<'a>(value: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn flag(value: &Map<String, Value>, key: &str) -> Option<bool> {
    match value.get(key) {
        None | Some(Value::Null) => Some(false),
        Some(value) => value.as_bool(),
    }
}
