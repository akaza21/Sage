use serde_json::{Map, Value, json};

use sage_acp_core::refused;
use sage_acp_core::{form_request, question_payload, url_request};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::BoundedVec,
    intent::{NormalizedPayload, PermissionOptionKind, ToolCategory},
};

use super::super::{
    IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{request_id_text, text},
};
use super::{
    CodexAdapter, ELICITATION_METHOD, PendingServerRequest, approval_text, project_server_request,
    reply,
};

pub(super) fn request(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    if adapter.bound_thread_id().is_none() {
        return answer_now(id, refused(false));
    }
    let thread = text(params, "threadId", 512)?;
    let Ok(server) = text(params, "serverName", 512) else {
        record_unprojected(ELICITATION_METHOD);
        return answer_now(id, refused(true));
    };
    let asking_turn = (params.get("turnId").and_then(Value::as_str))
        .filter(|_| adapter.has_active_turn())
        .and_then(|turn| adapter.turn_that_asks(thread, turn).ok().flatten());
    let Some(turn) = asking_turn else {
        return answer_now(id, refused(false));
    };
    let item = format!("mcp-elicitation-{}", request_id_text(id)?);
    if let Some(summary) = approval_text::tool_call(params) {
        if adapter.turn_access() == SessionAccessMode::FullAccess {
            return answer_now(id, json!({"action": "accept", "content": {}}));
        }
        let kinds = vec![
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::RejectOnce,
        ];
        let payload = NormalizedPayload::PermissionRequest {
            category: ToolCategory::Mcp,
            summary,
            always_allow_scopes: Default::default(),
            accepts_deny_reason: false,
            offered_option_kinds: Some(
                BoundedVec::new("permissionOptionKinds", kinds).expect("fixed permission choices"),
            ),
            reason: approval_text::reason(params, adapter.asks_from_helper(thread)),
            user_input: None,
            is_plan_approval: false,
        };
        return project_server_request(
            adapter,
            PendingServerRequest {
                object,
                method: ELICITATION_METHOD,
                always: Vec::new(),
                turn: &turn,
                item: &item,
                bytes: reply(id, "result", refused(true))?,
                payload,
                form: None,
                requested_permissions: None,
            },
        );
    }
    let request = match params.get("mode").and_then(Value::as_str) {
        Some("form") => params.get("requestedSchema").and_then(|schema| {
            let mut schema = schema.clone();
            strip_nulls(&mut schema);
            form_request(&schema)
        }),
        Some("url") => params
            .get("url")
            .and_then(Value::as_str)
            .and_then(url_request),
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
        let payload = question_payload(summary, message.as_deref(), request.clone())?;
        Some((payload, request))
    });
    let Some((payload, request)) = asked else {
        record_unprojected(ELICITATION_METHOD);
        return answer_now(id, refused(true));
    };
    project_server_request(
        adapter,
        PendingServerRequest {
            object,
            method: ELICITATION_METHOD,
            always: Vec::new(),
            turn: &turn,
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
