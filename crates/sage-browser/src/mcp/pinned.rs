use serde_json::{Map, Value, json};

use super::super::{
    BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest, BrowserScope,
    PinnedAppCallError, redact::redact_result, validate_request, validate_result,
};
use super::artifacts::{CallFailure, mcp_tool_ok, tool_error};
use super::{BrowserMcpError, ISSUED_OUTCOME_UNKNOWN, command_arguments, rejected};

pub(super) const SERVER_INSTRUCTIONS: &str = "Sage provides an authenticated in-app browser and sidebar Pinned Web Apps (such as Gmail, GitHub, Jira, Slack, LinkedIn, or Linear) that share the user's persisted login session. Before opening a new browser tab or asking the user to copy data from a web app, call listSurfaces (zero-RAM metadata query) to see which pinned apps and chat tabs are available. After openTab or navigate, call snapshotPage to read the page's text and interactive element handles. Pass scope: { appId } to snapshotPage, screenshot, waitFor, readConsole, readNetwork, or (when the app is marked interactive) act and same-origin navigate to work in the background without stealing UI focus. Never try to drive SSO or login pages—if a pinned app requires sign-in, ask the user to open it from the left sidebar and sign in manually.";

pub(super) fn list_surfaces<P: BrowserCapability>(
    port: &P,
    arguments: &Value,
) -> Result<Value, CallFailure> {
    let invalid = |detail: String| CallFailure::InvalidParams(format!("Invalid params: {detail}"));
    let arguments = arguments
        .as_object()
        .ok_or_else(|| invalid("arguments must be an object".into()))?;
    let mut include_chat_tabs = true;
    let mut include_pinned_apps = true;
    for (key, value) in arguments {
        let included = match key.as_str() {
            "includeChatTabs" => &mut include_chat_tabs,
            "includePinnedApps" => &mut include_pinned_apps,
            unknown => {
                return Err(invalid(format!(
                    "unknown field '{unknown}' for listSurfaces"
                )));
            }
        };
        if !value.is_null() {
            *included = value
                .as_bool()
                .ok_or_else(|| invalid(format!("'{key}' must be a boolean")))?;
        }
    }
    let payload = port
        .list_surfaces(include_chat_tabs, include_pinned_apps)
        .map_err(|failure| match failure {
            BrowserFailure::Denied => BrowserMcpError::Unauthorized,
            BrowserFailure::Capacity => BrowserMcpError::Capacity,
            _ => BrowserMcpError::Unavailable,
        })?;
    let value = serde_json::to_value(&payload).map_err(|_| BrowserMcpError::Unavailable)?;
    mcp_tool_ok(&value).map_err(Into::into)
}

pub(super) fn perform<P: BrowserCapability>(
    port: &mut P,
    session_id: &str,
    app_id: &str,
    kind: String,
    arguments: Map<String, Value>,
) -> Result<Value, CallFailure> {
    if app_id.is_empty() || app_id.len() > 64 || app_id.chars().any(char::is_control) {
        return Err(BrowserMcpError::InvalidRequest.into());
    }
    let arguments = command_arguments(arguments, kind)?;
    let command: BrowserCommand = serde_json::from_value(Value::Object(arguments))
        .map_err(|err| CallFailure::InvalidParams(format!("Invalid params: {err}")))?;
    validate_request(&BrowserRequest {
        scope: BrowserScope {
            session_id: session_id.to_owned(),
            tab_id: 1,
        },
        command: command.clone(),
    })
    .map_err(rejected)?;
    let refusal = match port.perform_pinned_app(app_id, &command) {
        Ok(mut result) => {
            redact_result(&mut result);
            validate_result(&result).map_err(|_| BrowserMcpError::Capacity)?;
            let payload = json!({
                "scope": { "sessionId": session_id, "appId": app_id },
                "result": result
            });
            return mcp_tool_ok(&payload).map_err(Into::into);
        }
        Err(PinnedAppCallError::ReadOnlyBlocked) => {
            "This pinned app is set to Read-only. Ask the user to switch its Agent access to Interactive in the left sidebar Apps section to perform actions or navigate."
        }
        Err(PinnedAppCallError::OriginMismatch) => {
            "This pinned app redirected away from its pinned origin (sign-in or SSO is likely required). Ask the user to click the app in the left sidebar and sign in manually."
        }
        Err(PinnedAppCallError::CrossOriginNavigateBlocked) => {
            "Navigating a pinned app to a different origin is blocked. Stay within its pinned origin or open a separate tab with openTab."
        }
        Err(PinnedAppCallError::CdpDisallowed) => {
            "Raw CDP commands are disallowed on pinned browser apps to protect authenticated sessions."
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::UserControl)) => {
            "The user took over this pinned app tab and has not handed it back. Tell the user you will continue once they hand it back."
        }
        Err(PinnedAppCallError::Failure(BrowserFailure::OutcomeUnknown)) => ISSUED_OUTCOME_UNKNOWN,
        Err(PinnedAppCallError::Failure(failure)) => {
            return Err(BrowserMcpError::from(failure).into());
        }
    };
    Ok(tool_error(refusal))
}
