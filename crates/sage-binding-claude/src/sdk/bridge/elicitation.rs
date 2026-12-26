use serde_json::Value;

use super::permission::{ANSWER, decision};
use super::{Asked, Inbound, MAX_TRACKED_TOOLS, Permission, PermissionAsk, SdkBridge};
use sage_acp_core::{MessageFields, accepted, form_request, refused, url_request};
use sage_acp_protocol::intent::{
    ToolCategory,
    user_input::{UserInputAnswers, UserInputRequest},
};

const ROW_TOOL: &str = "Elicitation";
const MESSAGE_CHARS: usize = 300;

impl SdkBridge {
    pub(super) fn elicitation(&mut self, request_id: &str, request: &Value, inbound: &mut Inbound) {
        if self.prompt.is_none()
            || self.declining
            || self.approvals_full()
            || self.tools.len() >= MAX_TRACKED_TOOLS
        {
            inbound.replies.push(decision(request_id, refused(false)));
            return;
        }
        let text = |key: &str| request.text(key);
        let form = match text("mode").unwrap_or("form") {
            "form" => request.get("requested_schema").and_then(form_request),
            "url" => text("url").and_then(url_request),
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
        let tool = format!("elicitation-{request_id}");
        self.tools
            .insert(tool.clone(), (ROW_TOOL.to_owned(), ToolCategory::Other));
        let ask = PermissionAsk {
            tool_name: ROW_TOOL.to_owned(),
            decision_reason: (!form.questions.as_slice().is_empty()).then(|| title.clone()),
            title: Some(title),
            once: ANSWER,
            user_input: Some(form.clone()),
            ..PermissionAsk::default()
        };
        let permission = Permission {
            request_id: request_id.to_owned(),
            asked: Asked::Form(Box::new(form)),
            input: Value::Null,
            tool,
            agent: None,
            request: Value::Null,
        };
        self.ask(permission, ask, inbound);
    }
}

pub(super) fn result(form: &UserInputRequest, answers: Option<&UserInputAnswers>) -> Value {
    match answers {
        Some(answers) if form.admit(answers).is_ok() => accepted(form, answers),
        _ => refused(true),
    }
}
