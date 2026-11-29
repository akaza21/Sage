//! MCP elicitation (`control_request/elicitation`, Agent SDK 0.3.332): an MCP server asks the
//! user to fill a form or open a link mid-tool. The shared elicitation form decides what Sage can
//! show exactly; the card is a question card on a row of its own, and Claude Code is answered as
//! MCP expects: `{action: "accept", content}`, `decline` or `cancel`.

use serde_json::Value;

use super::permission::{ANSWER, REJECT, decision};
use super::{
    BridgeEvent, Inbound, MAX_TRACKED_TOOLS, OPEN_APPROVALS, Permission, PermissionAsk,
    PermissionChoice, SdkBridge,
};
use crate::acp::{
    bindings::standard_acp::elicitation::{accepted, refused},
    elicitation_form,
};
use sage_acp_protocol::intent::{
    PermissionOptionKind,
    user_input::{UserInputAnswers, UserInputRequest},
};

const ROW_TOOL: &str = "Elicitation";
/// The server's message is the row's title; a longer one is cut here.
const MESSAGE_CHARS: usize = 300;

impl SdkBridge {
    pub(super) fn elicitation(&mut self, request_id: &str, request: &Value, inbound: &mut Inbound) {
        // Only a running turn can hold the card; nothing can ask otherwise.
        if self.prompt.is_none()
            || self.declining
            || self.permissions.len() + self.answering.len() >= OPEN_APPROVALS
            || self.tools.len() >= MAX_TRACKED_TOOLS
        {
            inbound.replies.push(decision(request_id, refused(false)));
            return;
        }
        let text = |key: &str| request.get(key).and_then(Value::as_str);
        let form = match text("mode").unwrap_or("form") {
            "form" => request
                .get("requested_schema")
                .and_then(elicitation_form::form_request),
            "url" => text("url").and_then(elicitation_form::url_request),
            _ => None,
        };
        let Some(form) = form else {
            inbound.replies.push(decision(request_id, refused(true)));
            return;
        };
        let server = text("display_name")
            .or_else(|| text("mcp_server_name"))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("An MCP server");
        let title = match text("message").filter(|message| !message.trim().is_empty()) {
            Some(message) => {
                let clipped: String = message.chars().take(MESSAGE_CHARS).collect();
                format!("{server}: {clipped}")
            }
            None => format!("{server} asks for input"),
        };
        let row = format!("elicitation-{request_id}");
        self.tools.insert(row.clone(), ROW_TOOL.to_owned());
        self.next_permission += 1;
        let wire_id = format!("perm-{}", self.next_permission);
        self.permissions.insert(
            wire_id.clone(),
            Permission {
                request_id: request_id.to_owned(),
                input: Value::Null,
                suggestions: None,
                questions: None,
                plan_exit: false,
                tool: row.clone(),
                agent: None,
                form: Some(Box::new(form.clone())),
            },
        );
        inbound
            .events
            .push(BridgeEvent::PermissionAsk(Box::new(PermissionAsk {
                wire_id,
                tool_call_id: row,
                tool_name: ROW_TOOL.to_owned(),
                input: Value::Null,
                title: Some(title.clone()),
                display_name: None,
                description: None,
                decision_reason: None,
                blocked_path: None,
                options: vec![
                    PermissionChoice {
                        id: ANSWER.to_owned(),
                        label: "Answer".to_owned(),
                        kind: PermissionOptionKind::AllowOnce,
                    },
                    PermissionChoice {
                        id: REJECT.to_owned(),
                        label: "No".to_owned(),
                        kind: PermissionOptionKind::RejectOnce,
                    },
                ],
                plan_exit: false,
                user_input: Some(form),
                elicitation_title: Some(title),
            })));
    }
}

/// Claude Code's answer for an elicitation card: its typed content once the user
/// answered, else a decline. Answers the form does not admit are a decline too.
pub(super) fn result(form: &UserInputRequest, answers: Option<&UserInputAnswers>) -> Value {
    match answers {
        Some(answers) if form.admit(answers).is_ok() => accepted(form, answers),
        _ => refused(true),
    }
}
