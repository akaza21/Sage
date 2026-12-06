use serde_json::{Map, Value};

use crate::acp::elicitation_form;
use sage_acp_core::elicitation::refused;

use super::super::{
    IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{request_id_text, text},
};
use super::{CodexAdapter, PendingServerRequest, project_server_request, reply};

pub(in crate::acp::bindings::codex) const ELICITATION_METHOD: &str =
    "mcpServer/elicitation/request";

pub(super) fn request(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    if adapter.bound_thread_id().is_none() {
        return answer_now(id, refused(false));
    }
    if adapter
        .expect_thread(text(params, "threadId", 512)?)
        .is_err()
    {
        return answer_now(id, refused(false));
    }
    let Ok(server) = text(params, "serverName", 512) else {
        record_unprojected(ELICITATION_METHOD);
        return answer_now(id, refused(true));
    };
    let turn = match params.get("turnId") {
        Some(Value::String(turn))
            if adapter.has_active_turn() && adapter.expect_turn(turn).is_ok() =>
        {
            turn
        }
        _ => return answer_now(id, refused(false)),
    };
    let request = match params.get("mode").and_then(Value::as_str) {
        Some("form") => params.get("requestedSchema").and_then(|schema| {
            let mut schema = schema.clone();
            strip_nulls(&mut schema);
            elicitation_form::form_request(&schema)
        }),
        Some("url") => params
            .get("url")
            .and_then(Value::as_str)
            .and_then(elicitation_form::url_request),
        _ => None,
    };
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .map(|message| format!("{server}: {message}"));
    let asked = request.and_then(|request| {
        let summary = if request.url.is_some() {
            "Open a link for an MCP server"
        } else {
            "Answer an MCP server's questions"
        };
        let payload =
            elicitation_form::question_payload(summary, message.as_deref(), request.clone())?;
        Some((payload, request))
    });
    let Some((payload, request)) = asked else {
        record_unprojected(ELICITATION_METHOD);
        return answer_now(id, refused(true));
    };
    let item = format!("mcp-elicitation-{}", request_id_text(id)?);
    project_server_request(
        adapter,
        PendingServerRequest {
            object,
            method: ELICITATION_METHOD,
            always: Vec::new(),
            turn,
            item: &item,
            bytes: reply(id, "result", refused(true))?,
            payload,
            form: Some(Box::new(request)),
            requested_permissions: None,
        },
    )
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, value| !value.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(values) => values.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

fn answer_now(id: &Value, result: Value) -> Result<IngressDisposition, IngressError> {
    Ok(IncomingEvent::HostToolReply {
        bytes: reply(id, "result", result)?,
    }
    .into())
}
