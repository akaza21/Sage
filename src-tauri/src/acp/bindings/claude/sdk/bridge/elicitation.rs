//! MCP elicitation (`control_request/elicitation`, Agent SDK 0.3.332): an MCP server asks the
//! user to fill a form or open a link mid-tool. The shared elicitation form decides what Sage can
//! show exactly; the card is a question card on a row of its own, and Claude Code is answered as
//! MCP expects: `{action: "accept", content}`, `decline` or `cancel`.

use serde_json::{Value, json};

use super::permission::{ANSWER, REJECT, decision};
use super::{Inbound, MAX_TRACKED_TOOLS, OPEN_APPROVALS, Permission, SdkBridge};
use crate::acp::{
    bindings::standard_acp::elicitation::{accepted, refused},
    elicitation_form,
};
use sage_acp_protocol::intent::user_input::{UserInputAnswers, UserInputRequest};

/// The `_meta.claudeCode.toolName` of an elicitation's row.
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
        // MCP's default mode is a form.
        let form = match text("mode").unwrap_or("form") {
            "form" => request
                .get("requested_schema")
                .and_then(elicitation_form::form_request),
            "url" => text("url").and_then(elicitation_form::url_request),
            _ => None,
        };
        // A form or link Sage cannot show exactly is declined, not guessed at.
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
        let tool_call = json!({"toolCallId": row, "title": title, "kind": "other", "status": "pending",
            "_meta": {"claudeCode": {"toolName": ROW_TOOL}}});
        let mut opened = tool_call.clone();
        opened["sessionUpdate"] = "tool_call".into();
        inbound.acp.push(self.update(opened));
        inbound.questions = Some(form.clone());
        self.next_permission += 1;
        self.permissions.insert(
            self.next_permission,
            Permission {
                request_id: request_id.to_owned(),
                input: Value::Null,
                suggestions: None,
                questions: None,
                plan_exit: false,
                tool: row,
                agent: None,
                form: Some(Box::new(form)),
            },
        );
        inbound.acp.push(json!({
            "jsonrpc": "2.0",
            "id": self.next_permission,
            "method": "session/request_permission",
            "params": {"sessionId": self.session_id, "toolCall": tool_call, "options": [
                {"optionId": ANSWER, "name": "Answer", "kind": "allow_once"},
                {"optionId": REJECT, "name": "No", "kind": "reject_once"},
            ]},
        }));
    }
}

/// Claude Code's answer for an elicitation card: its typed content once the user answered (a
/// link carries none), else a decline. Answers the form does not admit are a decline too.
pub(super) fn result(
    form: &UserInputRequest,
    selected: Option<&str>,
    answers: Option<&Value>,
) -> Value {
    if selected != Some(ANSWER) {
        return refused(true);
    }
    let answers = answers.cloned().unwrap_or_else(|| json!([]));
    match serde_json::from_value::<UserInputAnswers>(answers) {
        Ok(answers) if form.admit(&answers).is_ok() => accepted(form, &answers),
        _ => refused(true),
    }
}
