use std::hash::{Hash, Hasher};

use serde_json::{Map, Value, json};

use sage_acp_core::{MessageFields, admit_browse_url};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::BoundedVec,
    intent::{NormalizedPayload, PermissionOptionKind, ToolCategory, user_input::UserInputRequest},
    lifecycle::ServerRequestState,
};
use sage_core::limits::LIMITS;

use super::super::CODEX_BROWSE_TOOL_NAME;
use super::super::state::{
    ASYNC_USER_INPUT_TOOL, CodexAdapter, ELICITATION_METHOD, ExternalKind, PermissionRegistration,
    PermissionRequest, USER_INPUT_METHOD,
};
use super::{
    DenyResponse, IncomingEvent, IngressDisposition, IngressError, record_unprojected,
    support::{is_browse_alias, permission, request_id_text, text},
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
    let asks_permissions = method == "item/permissions/requestApproval";
    let bytes = reply(
        id,
        "result",
        if asks_permissions {
            json!({"permissions": {}})
        } else {
            json!({"decision": "decline"})
        },
    )?;
    let asking_turn = adapter.turn_that_asks(thread, turn)?;
    let Some(turn) = asking_turn.filter(|_| adapter.turn_access() != SessionAccessMode::FullAccess)
    else {
        return Ok(IncomingEvent::HostToolReply { bytes }.into());
    };
    let always_allow_scopes = super::super::state::always::session_scope(method);
    let payload = NormalizedPayload::PermissionRequest {
        category,
        summary: approval_text::summary(adapter, method, params, workspace_roots),
        offered_option_kinds: Some(BoundedVec::new(
            "permissionOptionKinds",
            offered_approval_kinds(params, !always_allow_scopes.is_empty()),
        )?),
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
            requested_permissions: params
                .get("permissions")
                .filter(|_| asks_permissions)
                .cloned(),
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
        turn, item, bytes, ..
    } = request;
    let request_id = request_id_text(request.object.get("id").ok_or(IngressError::Malformed)?)?;
    let external_request = match adapter
        .register_permission_request(PermissionRequest {
            id: request_id,
            fingerprint: request_fingerprint(request.object),
            method: request.method.to_owned(),
            turn_id: turn.to_owned(),
            item_id: item.to_owned(),
            response: bytes.clone(),
            state: ServerRequestState::Received,
            form: request.form,
            requested_permissions: request.requested_permissions,
        })
        .map_err(permission)?
    {
        PermissionRegistration::New(external) => external,
        PermissionRegistration::DuplicatePending => {
            return Ok(IngressDisposition::DuplicateServerRequest { denial: None });
        }
        PermissionRegistration::DuplicateCommitted(bytes) => {
            let denial = Some(bytes);
            return Ok(IngressDisposition::DuplicateServerRequest { denial });
        }
        PermissionRegistration::CapExceeded => {
            return Ok(IngressDisposition::AutoDeclineServerRequest { bytes });
        }
    };
    let event = IncomingEvent::Permission {
        turn_id: adapter.scoped_turn(turn)?,
        item_id: adapter.scoped_in_turn(ExternalKind::Item, turn, item)?,
        payload: request.payload,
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
    answer_now(
        id,
        "error",
        json!({"code": -32601, "message": "Sage does not implement this Codex server request"}),
    )
}

fn answer_now(id: &Value, field: &str, body: Value) -> Result<IngressDisposition, IngressError> {
    let bytes = reply(id, field, body)?;
    Ok(IncomingEvent::HostToolReply { bytes }.into())
}

fn reply(id: &Value, field: &str, body: Value) -> Result<Vec<u8>, IngressError> {
    let bytes =
        serde_json::to_vec(&json!({"id": id, field: body})).map_err(|_| IngressError::Malformed)?;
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
    adapter.expect_thread(thread)?;
    adapter.expect_turn(turn)?;
    let _call_id = text(params, "callId", 512)?;
    let tool = text(params, "tool", 128)?;
    let id = object.get("id").ok_or(IngressError::Malformed)?;
    if is_browse_alias(tool) {
        return Err(IngressError::UnsupportedServerRequest);
    }
    if tool != CODEX_BROWSE_TOOL_NAME {
        record_unprojected(tool);
        return answer_now(
            id,
            "result",
            tool_answer(false, "Sage does not provide this tool"),
        );
    }
    let href = params
        .object("arguments")
        .and_then(|arguments| arguments.text("url"))
        .and_then(admit_browse_url)
        .ok_or(IngressError::Malformed)?;
    answer_now(id, "result", tool_answer(true, &href))
}

fn tool_answer(success: bool, text: &str) -> Value {
    json!({"success": success, "contentItems": [{"type": "inputText", "text": text}]})
}

fn request_fingerprint(object: &Map<String, Value>) -> u64 {
    fn hash_members(members: &Map<String, Value>, hasher: &mut impl Hasher) {
        for (key, value) in members {
            key.hash(hasher);
            hash_value(value, hasher);
        }
    }
    fn hash_value(value: &Value, hasher: &mut impl Hasher) {
        std::mem::discriminant(value).hash(hasher);
        match value {
            Value::Null => {}
            Value::Bool(value) => value.hash(hasher),
            Value::Number(value) => value.to_string().hash(hasher),
            Value::String(value) => value.hash(hasher),
            Value::Array(values) => values.iter().for_each(|value| hash_value(value, hasher)),
            Value::Object(values) => hash_members(values, hasher),
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_members(object, &mut hasher);
    hasher.finish()
}
