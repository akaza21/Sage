use std::hash::{Hash, Hasher};

use serde_json::{Map, Value, json};

use sage_acp_core::{MessageFields, admit_browse_url};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::{
    NormalizedPayload, PermissionOptionKind, ToolCategory, user_input::UserInputRequest,
};
use sage_core::limits::LIMITS;

use super::super::CODEX_BROWSE_TOOL_NAME;
use super::super::state::{
    ASYNC_USER_INPUT_TOOL, CodexAdapter, ELICITATION_METHOD, ExternalKind, PermissionRegistration,
    PermissionRequestParams, USER_INPUT_METHOD,
};
use super::{
    DenyResponse, IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{identity, is_browse_alias, permission, request_id_text, text},
};

pub(super) fn server_request(
    adapter: &mut CodexAdapter,
    object: &Map<String, Value>,
    method: &str,
    params: &Map<String, Value>,
    workspace_roots: &[&std::path::Path],
) -> Result<IngressDisposition, IngressError> {
    if method == "item/tool/call" {
        return dynamic_tool_call(adapter, object, params);
    }
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    if method == USER_INPUT_METHOD {
        return user_input::request(adapter, object, params);
    }
    if method == ELICITATION_METHOD {
        return elicitation::request(adapter, object, params);
    }
    let Some(category) = approval_category(method) else {
        return unsupported_request(id, method);
    };
    let thread = text(params, "threadId", 512)?;
    let turn = text(params, "turnId", 512)?;
    let item = text(params, "itemId", 512)?;
    let result = if method == "item/permissions/requestApproval" {
        json!({"permissions": {}})
    } else {
        json!({"decision": "decline"})
    };
    let bytes = reply(id, "result", result)?;
    let asking_turn = adapter.turn_that_asks(thread, turn).map_err(identity)?;
    let Some(turn) = asking_turn.filter(|_| adapter.turn_access() != SessionAccessMode::FullAccess)
    else {
        return Ok(IncomingEvent::HostToolReply { bytes }.into());
    };
    let always_allow_scopes = super::super::state::always::session_scope(method);
    let offered = offered_approval_kinds(params, !always_allow_scopes.is_empty());
    if offered.contains(&PermissionOptionKind::AllowOnce)
        && approval_text::accepts_itself(adapter, method, params)
    {
        let bytes = reply(id, "result", json!({"decision": "accept"}))?;
        return Ok(IncomingEvent::HostToolReply { bytes }.into());
    }
    let requested_permissions = (method == "item/permissions/requestApproval")
        .then(|| params.get("permissions").cloned())
        .flatten();
    let operation = approval_text::summary(adapter, method, params, workspace_roots);
    let payload = NormalizedPayload::PermissionRequest {
        category,
        summary: operation,
        offered_option_kinds: Some(
            sage_acp_protocol::contract::BoundedVec::new("permissionOptionKinds", offered)
                .expect("fixed permission choices"),
        ),
        always_allow_scopes,
        accepts_deny_reason: false,
        reason: approval_text::reason(params, adapter.asks_from_helper(thread)),
        user_input: None,
        is_plan_approval: false,
    };
    project_server_request(
        adapter,
        PendingServerRequest {
            object,
            method,
            turn: &turn,
            item,
            bytes,
            payload,
            form: None,
            requested_permissions,
        },
    )
}

struct PendingServerRequest<'a> {
    object: &'a Map<String, Value>,
    method: &'a str,
    turn: &'a str,
    item: &'a str,
    bytes: Vec<u8>,
    payload: NormalizedPayload,
    form: Option<Box<UserInputRequest>>,
    requested_permissions: Option<Value>,
}

fn project_server_request(
    adapter: &mut CodexAdapter,
    request: PendingServerRequest<'_>,
) -> Result<IngressDisposition, IngressError> {
    let PendingServerRequest {
        object,
        method,
        turn,
        item,
        bytes,
        payload,
        form,
        requested_permissions,
    } = request;
    let request_id = request_id_text(object.get("id").ok_or(IngressError::Malformed)?)?;
    let external_request = match adapter
        .register_permission_request(PermissionRequestParams {
            request_id: &request_id,
            fingerprint: request_fingerprint(object),
            method,
            turn_id: turn,
            item_id: item,
            response: &bytes,
            form,
            requested_permissions,
        })
        .map_err(permission)?
    {
        PermissionRegistration::New(external) => external,
        PermissionRegistration::DuplicatePending => {
            return Ok(IngressDisposition::DuplicateServerRequest { denial: None });
        }
        PermissionRegistration::DuplicateCommitted(bytes) => {
            return Ok(IngressDisposition::DuplicateServerRequest {
                denial: Some(bytes),
            });
        }
        PermissionRegistration::CapExceeded => {
            return Ok(IngressDisposition::AutoDeclineServerRequest { bytes });
        }
    };
    let event = IncomingEvent::Permission {
        turn_id: adapter.scoped_turn(turn).map_err(identity)?,
        item_id: adapter
            .scoped_in_turn(ExternalKind::Item, turn, item)
            .map_err(identity)?,
        payload,
        denial: Box::new(DenyResponse {
            external_request,
            bytes,
        }),
    };
    Ok(event.into())
}

pub(super) mod approval_text;
mod elicitation;
pub(super) mod user_input;

fn offered_approval_kinds(params: &Map<String, Value>, always: bool) -> Vec<PermissionOptionKind> {
    use PermissionOptionKind::{AllowAlways, AllowOnce, RejectOnce};
    let decisions = params.list("availableDecisions");
    if decisions.is_some_and(|decisions| !decisions.iter().any(|decision| decision == "accept")) {
        vec![RejectOnce]
    } else if always {
        vec![AllowOnce, AllowAlways, RejectOnce]
    } else {
        vec![AllowOnce, RejectOnce]
    }
}

pub(crate) fn approval_category(method: &str) -> Option<ToolCategory> {
    match method {
        "item/commandExecution/requestApproval" => Some(ToolCategory::Execute),
        "item/fileChange/requestApproval" => Some(ToolCategory::Edit),
        "item/permissions/requestApproval" => Some(ToolCategory::Other),
        _ => None,
    }
}

fn unsupported_request(id: &Value, method: &str) -> Result<IngressDisposition, IngressError> {
    record_unprojected(method);
    let bytes = reply(
        id,
        "error",
        json!({"code": -32601, "message": "Sage does not implement this Codex server request"}),
    )?;
    Ok(IncomingEvent::HostToolReply { bytes }.into())
}

fn reply(id: &Value, field: &str, body: Value) -> Result<Vec<u8>, IngressError> {
    let mut frame = Map::new();
    frame.insert("id".to_owned(), id.clone());
    frame.insert(field.to_owned(), body);
    let bytes = serde_json::to_vec(&Value::Object(frame)).map_err(|_| IngressError::Malformed)?;
    if bytes.len() >= LIMITS.wire.frame_bytes as usize
        || bytes.iter().any(|byte| matches!(byte, b'\n' | b'\r'))
    {
        return Err(IngressError::FrameBytes);
    }
    Ok(bytes)
}

fn dynamic_tool_call(
    adapter: &CodexAdapter,
    object: &Map<String, Value>,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let thread = text(params, "threadId", 512)?;
    let turn = text(params, "turnId", 512)?;
    adapter.expect_thread(thread).map_err(identity)?;
    adapter.expect_turn(turn).map_err(identity)?;
    let _call_id = text(params, "callId", 512)?;
    let tool = text(params, "tool", 128)?;
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    if is_browse_alias(tool) {
        return Err(IngressError::UnsupportedServerRequest);
    }
    if tool != CODEX_BROWSE_TOOL_NAME {
        return unavailable_tool(id, tool);
    }
    let args = params.object("arguments").ok_or(IngressError::Malformed)?;
    let href = args
        .text("url")
        .and_then(admit_browse_url)
        .ok_or(IngressError::Malformed)?;
    let bytes = reply(
        id,
        "result",
        json!({
            "success": true,
            "contentItems": [{"type": "inputText", "text": href}]
        }),
    )?;
    Ok(IncomingEvent::HostToolReply { bytes }.into())
}

fn unavailable_tool(id: &Value, tool: &str) -> Result<IngressDisposition, IngressError> {
    record_unprojected(tool);
    let bytes = reply(
        id,
        "result",
        json!({
            "success": false,
            "contentItems": [{
                "type": "inputText",
                "text": "Sage does not provide this tool"
            }]
        }),
    )?;
    Ok(IncomingEvent::HostToolReply { bytes }.into())
}

fn request_fingerprint(object: &Map<String, Value>) -> u64 {
    fn hash_value(value: &Value, hasher: &mut impl Hasher) {
        std::mem::discriminant(value).hash(hasher);
        match value {
            Value::Null => {}
            Value::Bool(value) => value.hash(hasher),
            Value::Number(value) => value.to_string().hash(hasher),
            Value::String(value) => value.hash(hasher),
            Value::Array(values) => values.iter().for_each(|value| hash_value(value, hasher)),
            Value::Object(values) => values.iter().for_each(|(key, value)| {
                key.hash(hasher);
                hash_value(value, hasher);
            }),
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (key, value) in object {
        key.hash(&mut hasher);
        hash_value(value, &mut hasher);
    }
    hasher.finish()
}
