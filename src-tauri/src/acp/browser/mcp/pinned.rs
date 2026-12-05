use serde_json::{Map, Value, json};

use super::super::{
    BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest, BrowserScope,
    PinnedAppCallError, redact::redact_result, validate_request, validate_result,
};
use super::BrowserMcpError;

pub(super) const SERVER_INSTRUCTIONS: &str = "Sage provides an authenticated in-app browser and sidebar Pinned Web Apps (such as Gmail, GitHub, Jira, Slack, LinkedIn, or Linear) that share the user's persisted login session. Before opening a new browser tab or asking the user to copy data from a web app, call listSurfaces (zero-RAM metadata query) to see which pinned apps and chat tabs are available. After openTab or navigate, call snapshotPage to read the page's text and interactive element handles. Pass scope: { appId } to snapshotPage, screenshot, waitFor, readConsole, readNetwork, or (when the app is marked interactive) act and same-origin navigate to work in the background without stealing UI focus. Never try to drive SSO or login pages—if a pinned app requires sign-in, ask the user to open it from the left sidebar and sign in manually.";

pub(super) fn dispatch_list_surfaces<P: BrowserCapability>(
    port: &P,
    arguments: &Value,
) -> Result<Value, BrowserMcpError> {
    let args = arguments
        .as_object()
        .ok_or(BrowserMcpError::InvalidRequest)?;
    handle_list_surfaces(port, args)
}

pub(super) fn handle_list_surfaces<P: BrowserCapability>(
    port: &P,
    arguments: &Map<String, Value>,
) -> Result<Value, BrowserMcpError> {
    let mut include_chat_tabs = true;
    let mut include_pinned_apps = true;
    for (key, value) in arguments {
        match (key.as_str(), value.as_bool()) {
            ("includeChatTabs", Some(flag)) => include_chat_tabs = flag,
            ("includePinnedApps", Some(flag)) => include_pinned_apps = flag,
            _ => return Err(BrowserMcpError::InvalidRequest),
        }
    }
    let payload = port
        .list_surfaces(include_chat_tabs, include_pinned_apps)
        .map_err(|failure| match failure {
            BrowserFailure::Denied => BrowserMcpError::Unauthorized,
            BrowserFailure::Capacity => BrowserMcpError::Capacity,
            _ => BrowserMcpError::Unavailable,
        })?;
    let text = serde_json::to_string(&payload).map_err(|_| BrowserMcpError::Unavailable)?;
    Ok(json!({"content":[{"type":"text","text":text}],"isError":false}))
}

pub(super) struct PinnedDispatch<'a> {
    pub session_id: &'a str,
    pub fixed_scope: bool,
    pub tab_id_supplied: bool,
    pub app_id: &'a str,
    pub kind: String,
    pub arguments: Map<String, Value>,
}

pub(super) fn dispatch_pinned_scope<P: BrowserCapability>(
    port: &mut P,
    req: PinnedDispatch<'_>,
    dispatched: &mut bool,
) -> Result<Value, BrowserMcpError> {
    if req.kind == "openTab" || req.tab_id_supplied {
        return Err(BrowserMcpError::InvalidRequest);
    }
    if req.fixed_scope {
        return Err(BrowserMcpError::Unauthorized);
    }
    *dispatched = true;
    handle_pinned_app_call(port, req.session_id, req.app_id, req.arguments, req.kind)
}

pub(super) fn handle_pinned_app_call<P: BrowserCapability>(
    port: &mut P,
    session_id: &str,
    app_id: &str,
    mut arguments: Map<String, Value>,
    kind: String,
) -> Result<Value, BrowserMcpError> {
    if app_id.is_empty() || app_id.len() > 64 || app_id.chars().any(char::is_control) {
        return Err(BrowserMcpError::InvalidRequest);
    }
    if arguments.contains_key("kind") {
        return Err(BrowserMcpError::InvalidRequest);
    }
    if kind == "act"
        && arguments
            .get("action")
            .and_then(Value::as_object)
            .is_some_and(|action| !action.contains_key("kind"))
    {
        return Err(BrowserMcpError::InvalidActionShape);
    }
    arguments.insert("kind".into(), Value::String(kind));
    let command: BrowserCommand = serde_json::from_value(Value::Object(arguments))
        .map_err(|_| BrowserMcpError::InvalidRequest)?;
    // Validate command shape and limits using the existing request validator.
    let synthetic = BrowserRequest {
        scope: BrowserScope {
            session_id: session_id.to_owned(),
            tab_id: 1,
        },
        command: command.clone(),
    };
    if let Err(failure) = validate_request(&synthetic) {
        return Err(match failure {
            BrowserFailure::Capacity => BrowserMcpError::Capacity,
            _ => BrowserMcpError::InvalidRequest,
        });
    }
    let outcome = port.perform_pinned_app(app_id, &command);
    let mut result = match outcome {
        Ok(res) => res,
        Err(PinnedAppCallError::ReadOnlyBlocked) => {
            return Ok(json!({
                "content":[{"type":"text","text":"This pinned app is set to Read-only. Ask the user to switch its Agent access to Interactive in the left sidebar Apps section to perform actions or navigate."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::OriginMismatch) => {
            return Ok(json!({
                "content":[{"type":"text","text":"This pinned app redirected away from its pinned origin (sign-in or SSO is likely required). Ask the user to click the app in the left sidebar and sign in manually."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::CrossOriginNavigateBlocked) => {
            return Ok(json!({
                "content":[{"type":"text","text":"Navigating a pinned app to a different origin is blocked. Stay within its pinned origin or open a separate tab with openTab."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::CdpDisallowed) => {
            return Ok(json!({
                "content":[{"type":"text","text":"Raw CDP commands are disallowed on pinned browser apps to protect authenticated sessions."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::UserControl)) => {
            return Ok(json!({
                "content":[{"type":"text","text":"The user took over this pinned app tab and has not handed it back. Tell the user you will continue once they hand it back."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::OutcomeUnknown)) => {
            return Ok(json!({
                "content":[{"type":"text","text":"The browser operation was issued, but its outcome is unknown. Do not retry automatically; inspect the page state first."}],
                "isError":true
            }));
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::Denied)) => {
            return Err(BrowserMcpError::Unauthorized);
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::Capacity)) => {
            return Err(BrowserMcpError::Capacity);
        }
        Err(PinnedAppCallError::Failure(
            BrowserFailure::InvalidRequest | BrowserFailure::StaleHandle,
        )) => {
            return Err(BrowserMcpError::InvalidRequest);
        }
        Err(PinnedAppCallError::Failure(_)) => {
            return Err(BrowserMcpError::Unavailable);
        }
    };
    redact_result(&mut result);
    validate_result(&result).map_err(|_| BrowserMcpError::Capacity)?;
    let payload = json!({
        "scope": { "sessionId": session_id, "appId": app_id },
        "result": result
    });
    let text = serde_json::to_string(&payload).map_err(|_| BrowserMcpError::Unavailable)?;
    Ok(json!({"content":[{"type":"text","text":text}],"isError":false}))
}
