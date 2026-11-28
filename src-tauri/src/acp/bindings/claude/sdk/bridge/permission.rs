//! Requests beyond the session's card limit are declined here, before the session sees them. A
//! request with no turn open (a background subagent's) opens one once Sage has prompted.

use serde_json::{Value, json};

use super::{
    AfterAnswer, BridgeError, Inbound, MAX_TRACKED_TOOLS, OPEN_APPROVALS, Permission, SdkBridge,
};
use crate::acp::bindings::{claude::sdk::tools::tool_fields, standard_acp::elicitation::refused};

const ALLOW_ONCE: &str = "allow_once";
pub(super) const ANSWER: &str = "answer";
const ALLOW_ALWAYS: &str = "allow_always";
/// Allow-always on a file edit: Claude Code switches to accepting edits,
/// which Sage's mode guard admits for the rest of the turn.
const ALLOW_EDITS: &str = "allow-always-accept-edits";
pub(super) const REJECT: &str = "reject";
/// Allow-always into one settings destination Claude Code suggested: the
/// option id is this prefix and the destination.
const ALLOW_INTO: &str = "allow-always-";
/// The destinations Claude Code writes suggested rules to, with the scope
/// each reaches. A destination not listed here is never offered.
const DESTINATIONS: [(&str, &str); 4] = [
    ("session", "Yes, and don't ask again this session"),
    ("localSettings", "Yes, and don't ask again in this project"),
    (
        "projectSettings",
        "Yes, and don't ask again in this project, for everyone",
    ),
    ("userSettings", "Yes, and don't ask again in any project"),
];
/// Longest refusal reason forwarded as Claude Code's deny message.
const REASON_MAX_BYTES: usize = 2048;
const EXIT_PLAN: [(&str, &str, &str, &str); 2] = [
    (
        "exit-plan-default",
        "allow_once",
        "Yes, and ask before edits",
        "default",
    ),
    (
        "exit-plan-accept-edits",
        "allow_always",
        "Yes, and accept edits",
        "acceptEdits",
    ),
];
const DECLINED: &str = "The user declined this tool use.";
const KEEP_PLANNING: &str =
    "The user chose to keep planning. Stop and wait for the user to say what to change.";
const TOO_MANY: &str = "Too many approvals are already waiting for the user.";
const NO_TURN: &str = "No turn has started yet, so no one can approve this now.";
/// Questions beyond what a Sage card shows; declining with this reason makes
/// Claude ask in its reply instead.
const QUESTIONS_UNSUPPORTED: &str = "Sage cannot show these questions. \
Ask the user the question in your reply instead.";

impl SdkBridge {
    pub(super) fn can_use_tool(
        &mut self,
        request_id: &str,
        request: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let name = request
            .get("tool_name")
            .and_then(Value::as_str)
            .ok_or(BridgeError::Frame)?;
        if !self.prompted {
            inbound.replies.push(decision(request_id, deny(NO_TURN)));
            return Ok(());
        }
        if self.declining {
            inbound.replies.push(decision(request_id, deny(DECLINED)));
            return Ok(());
        }
        if self.permissions.len() + self.answering.len() >= OPEN_APPROVALS {
            inbound.replies.push(decision(request_id, deny(TOO_MANY)));
            return Ok(());
        }
        let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
        let questions = match name {
            "AskUserQuestion" => match super::questions::questions(&input) {
                Some((request, texts)) => Some((request, texts)),
                None => {
                    let reply = decision(request_id, deny(QUESTIONS_UNSUPPORTED));
                    inbound.replies.push(reply);
                    return Ok(());
                }
            },
            _ => None,
        };
        let suggestions = request
            .get("permission_suggestions")
            .and_then(Value::as_array)
            .map(|rules| admitted_suggestions(rules))
            .filter(|rules| !rules.is_empty());
        let accepts_edits = suggestions
            .as_ref()
            .is_some_and(|rules| rules.iter().any(|rule| rule["type"] == "setMode"));
        let suggestions = suggestions.map(Value::Array);
        let mut tool_call = tool_fields(name, &input);
        let tool_call_id = request
            .get("tool_use_id")
            .and_then(Value::as_str)
            .map_or_else(|| format!("permission-{request_id}"), str::to_owned);
        // A subagent's tool, or one past the tracked rows, has no row yet;
        // the card needs one, and the turn's end must be able to finish it.
        tool_call.insert("toolCallId".into(), tool_call_id.clone().into());
        tool_call.insert("status".into(), "pending".into());
        if !self.tools.contains_key(&tool_call_id) {
            if self.tools.len() >= MAX_TRACKED_TOOLS {
                inbound.replies.push(decision(request_id, deny(TOO_MANY)));
                return Ok(());
            }
            self.tools.insert(tool_call_id.clone(), name.to_owned());
            let mut row = tool_call.clone();
            row.insert("sessionUpdate".into(), "tool_call".into());
            inbound.acp.push(self.update(row.into()));
        }
        if let Some(title) = request.get("title").and_then(Value::as_str) {
            tool_call.insert("title".into(), title.into());
        }
        let mut options = if name == "ExitPlanMode" {
            EXIT_PLAN
                .iter()
                .map(|(id, kind, label, _)| json!({"optionId": id, "name": label, "kind": kind}))
                .collect()
        } else {
            vec![json!({"optionId": ALLOW_ONCE, "name": "Yes", "kind": "allow_once"})]
        };
        let questions = questions.map(|(request, texts)| {
            inbound.questions = Some(request);
            options = vec![json!({"optionId": ANSWER, "name": "Answer", "kind": "allow_once"})];
            texts
        });
        if let Some(rules) = suggestions
            .as_ref()
            .and_then(Value::as_array)
            .filter(|_| questions.is_none() && name != "ExitPlanMode")
        {
            options.extend(always_options(rules, accepts_edits));
        }
        options.push(json!({"optionId": REJECT, "name": "No", "kind": "reject_once"}));
        if self.prompt.is_none() {
            inbound.started = true;
            self.approval_turn = true;
        }
        self.next_permission += 1;
        self.permissions.insert(
            self.next_permission,
            Permission {
                request_id: request_id.to_owned(),
                input,
                suggestions,
                questions,
                plan_exit: name == "ExitPlanMode",
                agent: request
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                tool: tool_call_id,
                form: None,
            },
        );
        inbound.acp.push(json!({
            "jsonrpc": "2.0",
            "id": self.next_permission,
            "method": "session/request_permission",
            "params": {"sessionId": self.session_id, "toolCall": tool_call, "options": options},
        }));
        Ok(())
    }

    /// Claude Code withdrew an approval it asked for.
    pub(super) fn withdraw(
        &mut self,
        sdk: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let request_id = sdk
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or(BridgeError::Frame)?;
        self.permissions.retain(|wire, permission| {
            let keep = permission.request_id != request_id;
            if !keep {
                inbound.withdrawn.push(*wire);
            }
            keep
        });
        Ok(())
    }

    /// Declines every open approval: Claude Code still waits on them.
    pub(super) fn decline_open(&mut self, inbound: &mut Inbound) {
        let wires = self.deny_open(inbound);
        inbound.withdrawn.extend(wires);
    }

    /// Declines every open approval; returns their cards' wire ids.
    pub(super) fn deny_open(&mut self, inbound: &mut Inbound) -> Vec<u64> {
        let mut wires = Vec::with_capacity(self.permissions.len());
        for (wire, permission) in std::mem::take(&mut self.permissions) {
            wires.push(wire);
            let response = match permission.form {
                Some(_) => refused(false),
                None => deny(DECLINED),
            };
            inbound
                .replies
                .push(decision(&permission.request_id, response));
        }
        wires
    }

    pub(super) fn withdraw_open(&mut self, inbound: &mut Inbound) {
        inbound
            .withdrawn
            .extend(std::mem::take(&mut self.permissions).into_keys());
    }

    pub(super) fn permission_reply(
        &mut self,
        id: &Value,
        result: Option<&Value>,
    ) -> Result<Value, BridgeError> {
        let wire = id.as_u64().ok_or(BridgeError::Unsupported)?;
        let permission = self
            .permissions
            .remove(&wire)
            .ok_or(BridgeError::Unsupported)?;
        let outcome = result
            .and_then(|result| result.get("outcome"))
            .ok_or(BridgeError::Unsupported)?;
        let selected = (outcome.get("outcome").and_then(Value::as_str) == Some("selected"))
            .then(|| outcome.get("optionId").and_then(Value::as_str))
            .flatten();
        self.answering.insert(permission.request_id.clone());
        if let Some(form) = &permission.form {
            let answers = result.and_then(|result| result.get("answers"));
            let response = super::elicitation::result(form, selected, answers);
            if response["action"] == "accept" {
                let row = AfterAnswer::Finish(permission.tool);
                self.after_answer.insert(permission.request_id.clone(), row);
            } else {
                // Sage settles a refused card's row itself.
                self.tools.remove(&permission.tool);
            }
            return Ok(decision(&permission.request_id, response));
        }
        // Sage's runtime adds the user's written reason to a refusal.
        let reason = result
            .and_then(|result| result.get("reason"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && reason.len() <= REASON_MAX_BYTES);
        let response = if let Some(texts) = &permission.questions {
            let cancelled = outcome.get("outcome").and_then(Value::as_str) == Some("cancelled");
            let answers = (selected == Some(ANSWER)).then(|| result.and_then(|r| r.get("answers")));
            if cancelled {
                deny(reason.unwrap_or(DECLINED))
            } else {
                let input = super::questions::answered(&permission.input, texts, answers.flatten());
                json!({"behavior": "allow", "updatedInput": input})
            }
        } else {
            Self::response(
                permission.input,
                permission.suggestions,
                permission.plan_exit,
                selected,
                reason,
            )
        };
        if response["behavior"] == "allow" {
            let row = AfterAnswer::Run(permission.tool.clone());
            self.after_answer.insert(permission.request_id.clone(), row);
            self.allowed_tools.insert(permission.tool, permission.agent);
        }
        Ok(decision(&permission.request_id, response))
    }

    /// What Claude Code is told for the option a card's answer selected.
    fn response(
        input: Value,
        suggestions: Option<Value>,
        plan_exit: bool,
        selected: Option<&str>,
        reason: Option<&str>,
    ) -> Value {
        match selected {
            Some(ALLOW_ONCE) => json!({"behavior": "allow", "updatedInput": input}),
            Some(ALLOW_ALWAYS | ALLOW_EDITS) => json!({
                "behavior": "allow",
                "updatedInput": input,
                "updatedPermissions": suggestions.unwrap_or_else(|| json!([])),
            }),
            Some(option) if option.starts_with(ALLOW_INTO) => {
                let destination = &option[ALLOW_INTO.len()..];
                let rules: Vec<Value> = suggestions
                    .as_ref()
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|rule| rule["destination"] == destination)
                    .cloned()
                    .collect();
                if rules.is_empty() {
                    deny(DECLINED)
                } else {
                    json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": rules})
                }
            }
            Some(option) => match EXIT_PLAN.iter().find(|(id, ..)| *id == option) {
                Some((.., mode)) => json!({
                    "behavior": "allow",
                    "updatedInput": input,
                    "updatedPermissions": [{"type": "setMode", "mode": mode, "destination": "session"}],
                }),
                None => deny(DECLINED),
            },
            // Declining a plan asks Claude to stop and wait for the user to
            // say what to change. An interrupt instead makes Claude Code end
            // the turn with an error result, which reads as a failed turn.
            // The user's reason, when given, says what to change instead.
            None => deny(reason.unwrap_or(if plan_exit { KEEP_PLANNING } else { DECLINED })),
        }
    }
}

/// One allow-always option per settings destination Claude Code suggested
/// rules for, in its order; a switch into accepting edits stays one option.
fn always_options(rules: &[Value], accepts_edits: bool) -> Vec<Value> {
    if accepts_edits {
        return vec![
            json!({"optionId": ALLOW_EDITS, "name": "Yes, and accept edits for this turn", "kind": "allow_always"}),
        ];
    }
    let mut options: Vec<Value> = Vec::new();
    for rule in rules {
        let Some((destination, name)) = DESTINATIONS
            .iter()
            .find(|(destination, _)| rule["destination"] == *destination)
        else {
            continue;
        };
        let id = format!("{ALLOW_INTO}{destination}");
        if !options
            .iter()
            .any(|option| option["optionId"] == id.as_str())
        {
            options.push(json!({"optionId": id, "name": name, "kind": "allow_always"}));
        }
    }
    if options.is_empty() {
        options.push(
            json!({"optionId": ALLOW_ALWAYS, "name": "Yes, and don't ask again", "kind": "allow_always"}),
        );
    }
    options
}

/// Claude Code's suggested rules without any mode switch other than into
/// accepting edits, the only one a permission answer may widen a turn to.
fn admitted_suggestions(rules: &[Value]) -> Vec<Value> {
    rules
        .iter()
        .filter(|rule| rule["type"] != "setMode" || rule["mode"] == "acceptEdits")
        .cloned()
        .collect()
}

fn deny(message: &str) -> Value {
    json!({"behavior": "deny", "message": message})
}

pub(super) fn decision(request_id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}
