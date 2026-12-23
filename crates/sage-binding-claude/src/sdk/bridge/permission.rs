use serde_json::{Value, json};

use super::permission_suggestions::{
    ALLOW_ONCE, DECLINED, EXIT_PLAN, admitted_suggestions, always_option_ids, always_options,
    opt_text, permission_response_payload, refuse,
};
pub(super) use super::permission_suggestions::{ANSWER, REJECT, decision, deny};
use super::{
    AfterAnswer, BridgeError, BridgeEvent, Inbound, MAX_TRACKED_TOOLS, OPEN_APPROVALS, Permission,
    PermissionAsk, PermissionChoice, SdkBridge, Withdrawal,
};
use crate::option_admitted;
use sage_acp_core::refused;
use sage_acp_protocol::{intent::PermissionOptionKind, permissions::PermissionDecision};

const REASON_MAX_BYTES: usize = 2048;
const TOO_MANY: &str = "Too many approvals are already waiting for the user.";
const STOPPED: &str = "The user stopped the turn before answering this request.";
const UNANSWERED: &str = "Sage closed this request before the user could answer it. \
The user has not declined it.";
const NO_TURN: &str = "No turn has started yet, so no one can approve this now.";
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
            inbound.replies.push(decision(request_id, deny(UNANSWERED)));
            return Ok(());
        }
        if self.permissions.len() + self.answering.len() >= OPEN_APPROVALS {
            inbound.replies.push(decision(request_id, deny(TOO_MANY)));
            return Ok(());
        }
        let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
        let (user_input, question_texts) = match name {
            "AskUserQuestion" => match super::questions::questions(&input) {
                Some((req, texts)) => (Some(req), Some(texts)),
                None => {
                    inbound
                        .replies
                        .push(decision(request_id, deny(QUESTIONS_UNSUPPORTED)));
                    return Ok(());
                }
            },
            _ => (None, None),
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
        let tool_call_id = request
            .get("tool_use_id")
            .and_then(Value::as_str)
            .map_or_else(|| format!("permission-{request_id}"), str::to_owned);
        if !self.tools.contains_key(&tool_call_id) {
            if self.tools.len() >= MAX_TRACKED_TOOLS {
                inbound.replies.push(decision(request_id, deny(TOO_MANY)));
                return Ok(());
            }
            let category = crate::sdk::tools::ToolSpec::from_call(name, &input).category;
            self.tools
                .insert(tool_call_id.clone(), (name.to_owned(), category));
            inbound.events.push(BridgeEvent::ToolStart {
                id: tool_call_id.clone(),
                name: name.to_owned(),
                input: input.clone(),
                display_title: None,
                asked_again: false,
            });
        }
        let mut options = if name == "ExitPlanMode" {
            EXIT_PLAN
                .iter()
                .map(|(id, kind, label, _)| PermissionChoice {
                    id: (*id).to_owned(),
                    label: (*label).to_owned(),
                    kind: *kind,
                })
                .collect()
        } else if question_texts.is_some() {
            vec![PermissionChoice {
                id: ANSWER.to_owned(),
                label: "Answer".to_owned(),
                kind: PermissionOptionKind::AllowOnce,
            }]
        } else {
            vec![PermissionChoice {
                id: ALLOW_ONCE.to_owned(),
                label: "Yes".to_owned(),
                kind: PermissionOptionKind::AllowOnce,
            }]
        };
        if let Some(rules) = suggestions
            .as_ref()
            .and_then(Value::as_array)
            .filter(|_| question_texts.is_none() && name != "ExitPlanMode")
        {
            options.extend(always_options(rules, accepts_edits));
        }
        options.push(PermissionChoice {
            id: REJECT.to_owned(),
            label: "No".to_owned(),
            kind: PermissionOptionKind::RejectOnce,
        });
        if self.prompt.is_none() {
            inbound.started = true;
            self.approval_turn = true;
        }
        self.next_permission += 1;
        let wire_id = format!("perm-{}", self.next_permission);
        self.permissions.insert(
            wire_id.clone(),
            Permission {
                request_id: request_id.to_owned(),
                input: input.clone(),
                suggestions,
                questions: question_texts,
                plan_exit: name == "ExitPlanMode",
                agent: request
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                tool: tool_call_id.clone(),
                request: request.clone(),
                form: None,
            },
        );
        inbound
            .events
            .push(BridgeEvent::PermissionAsk(Box::new(PermissionAsk {
                wire_id,
                tool_call_id,
                tool_name: name.to_owned(),
                input,
                title: opt_text(request, "title"),
                display_name: opt_text(request, "display_name"),
                description: opt_text(request, "description"),
                decision_reason: opt_text(request, "decision_reason"),
                blocked_path: opt_text(request, "blocked_path"),
                options,
                plan_exit: name == "ExitPlanMode",
                user_input,
                elicitation_title: None,
            })));
        Ok(())
    }

    pub(super) fn withdraw(
        &mut self,
        sdk: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let request_id = sdk
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or(BridgeError::Frame)?;
        let asked = (self.permissions.iter())
            .find(|(_, permission)| permission.request_id == request_id)
            .map(|(wire_id, _)| wire_id.clone());
        if let Some(wire_id) = asked
            && let Some(permission) = self.permissions.remove(&wire_id)
        {
            let tool_goes_on = permission.request["tool_use_id"].is_string();
            if tool_goes_on {
                self.answered_elsewhere
                    .insert(permission.tool, permission.agent);
            }
            inbound
                .events
                .push(BridgeEvent::PermissionWithdrawn(Withdrawal {
                    wire_id,
                    tool_goes_on,
                }));
        }
        Ok(())
    }

    pub(super) fn withdraw_subagent(&mut self, key: &str, inbound: &mut Inbound) {
        let mut answered_elsewhere = std::mem::take(&mut self.answered_elsewhere);
        let owned = |agent: &Option<String>, tool: &str| {
            self.asking_subagent(agent.as_deref(), tool)
                .is_some_and(|(owner, _)| owner == key)
        };
        answered_elsewhere.retain(|tool, agent| !owned(agent, tool));
        let withdrawn: Vec<String> = self
            .permissions
            .iter()
            .filter(|(_, permission)| owned(&permission.agent, &permission.tool))
            .map(|(wire_id, _)| wire_id.clone())
            .collect();
        self.answered_elsewhere = answered_elsewhere;
        for wire_id in withdrawn {
            self.permissions.remove(&wire_id);
            inbound
                .events
                .push(BridgeEvent::PermissionWithdrawn(Withdrawal {
                    wire_id,
                    tool_goes_on: false,
                }));
        }
    }

    pub(super) fn decline_open(&mut self, inbound: &mut Inbound) {
        let wires = self.deny_open(inbound);
        for wire_id in wires {
            inbound
                .events
                .push(BridgeEvent::PermissionWithdrawn(Withdrawal {
                    wire_id,
                    tool_goes_on: false,
                }));
        }
    }

    pub(super) fn deny_open(&mut self, inbound: &mut Inbound) -> Vec<String> {
        let mut wires = Vec::with_capacity(self.permissions.len());
        for (wire_id, permission) in std::mem::take(&mut self.permissions) {
            wires.push(wire_id);
            inbound.replies.push(self.unanswered(&permission));
        }
        wires
    }

    fn unanswered(&self, permission: &Permission) -> Value {
        let response = match permission.form {
            Some(_) => refused(false),
            None if self.interrupted => deny(STOPPED),
            None => deny(UNANSWERED),
        };
        decision(&permission.request_id, response)
    }

    pub(super) fn withdraw_open(&mut self, inbound: &mut Inbound) {
        let mut in_asked_order: Vec<_> =
            std::mem::take(&mut self.permissions).into_iter().collect();
        in_asked_order.sort_by_key(|(wire_id, _)| wire_id.len());
        for (wire_id, permission) in in_asked_order {
            let outlives_turn = self.outlives_turn(&permission);
            if permission.form.is_some() || (outlives_turn && self.interrupted) {
                inbound.replies.push(self.unanswered(&permission));
            } else if outlives_turn {
                self.outlived
                    .push((permission.request_id, permission.request));
            }
            inbound
                .events
                .push(BridgeEvent::PermissionWithdrawn(Withdrawal {
                    wire_id,
                    tool_goes_on: false,
                }));
        }
    }

    pub(in crate::sdk) fn ask_outlived(&mut self) -> Result<Option<Inbound>, BridgeError> {
        if self.outlived.is_empty() {
            return Ok(None);
        }
        let mut inbound = Inbound::default();
        for (request_id, request) in std::mem::take(&mut self.outlived) {
            self.can_use_tool(&request_id, &request, &mut inbound)?;
        }
        for event in &mut inbound.events {
            if let BridgeEvent::ToolStart { asked_again, .. } = event {
                *asked_again = true;
            }
        }
        Ok(Some(inbound))
    }

    pub(super) fn permission_reply(
        &mut self,
        wire_id: &str,
        decision_value: &PermissionDecision,
    ) -> Result<Value, BridgeError> {
        let permission = self
            .permissions
            .get(wire_id)
            .ok_or(BridgeError::Unsupported)?;
        let selected_option = match decision_value {
            PermissionDecision::Ask => return Err(BridgeError::Unsupported),
            PermissionDecision::AllowOnce => Some(if permission.plan_exit {
                EXIT_PLAN[0].0.to_owned()
            } else if permission.questions.is_some() || permission.form.is_some() {
                ANSWER.to_owned()
            } else {
                ALLOW_ONCE.to_owned()
            }),
            PermissionDecision::AllowAlways(scope) => {
                if permission.questions.is_some() || permission.form.is_some() {
                    return Err(BridgeError::Unsupported);
                }
                let option_id = if permission.plan_exit {
                    let chosen = scope.as_ref().map(|s| s.as_str()).unwrap_or(EXIT_PLAN[1].0);
                    if chosen != EXIT_PLAN[1].0 {
                        return Err(BridgeError::Unsupported);
                    }
                    chosen.to_owned()
                } else {
                    let offered = always_option_ids(permission.suggestions.as_ref());
                    let chosen = match scope {
                        None => offered.first().cloned(),
                        Some(s) => offered.into_iter().find(|id| id == s.as_str()),
                    }
                    .ok_or(BridgeError::Unsupported)?;
                    if !option_admitted(&chosen, "allow_always", permission.plan_exit) {
                        return Err(BridgeError::Unsupported);
                    }
                    chosen
                };
                Some(option_id)
            }
            PermissionDecision::Answer(_) => {
                if permission.questions.is_none() && permission.form.is_none() {
                    return Err(BridgeError::Unsupported);
                }
                Some(ANSWER.to_owned())
            }
            PermissionDecision::Deny(_) => None,
        };
        let permission = self
            .permissions
            .remove(wire_id)
            .ok_or(BridgeError::Unsupported)?;
        self.answering.insert(permission.request_id.clone());
        if let Some(form) = &permission.form {
            let answers = match decision_value {
                PermissionDecision::Answer(answers) => Some(answers),
                PermissionDecision::AllowOnce => None,
                PermissionDecision::Deny(_) => None,
                _ => return Err(BridgeError::Unsupported),
            };
            let response = super::elicitation::result(form, answers);
            if response["action"] == "accept" {
                self.after_answer.insert(
                    permission.request_id.clone(),
                    AfterAnswer::Finish(permission.tool),
                );
            } else {
                self.tools.remove(&permission.tool);
            }
            return Ok(decision(&permission.request_id, response));
        }
        let reason = decision_value
            .deny_reason()
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && reason.len() <= REASON_MAX_BYTES);
        let response = if let Some(texts) = &permission.questions {
            match decision_value {
                PermissionDecision::Deny(_) => refuse(reason, DECLINED),
                PermissionDecision::Answer(answers) => {
                    let input = super::questions::answered(&permission.input, texts, answers);
                    json!({"behavior": "allow", "updatedInput": input})
                }
                PermissionDecision::AllowOnce => {
                    json!({"behavior": "allow", "updatedInput": permission.input})
                }
                _ => return Err(BridgeError::Unsupported),
            }
        } else {
            permission_response_payload(
                permission.input,
                permission.suggestions,
                permission.plan_exit,
                selected_option.as_deref(),
                reason,
            )
        };
        if response["behavior"] == "allow" {
            self.after_answer.insert(
                permission.request_id.clone(),
                AfterAnswer::Run(permission.tool.clone()),
            );
            self.allowed_tools.insert(permission.tool, permission.agent);
        }
        Ok(decision(&permission.request_id, response))
    }

    pub(super) fn cancel_permission(&mut self, wire_id: &str) -> Result<Value, BridgeError> {
        let permission = self
            .permissions
            .remove(wire_id)
            .ok_or(BridgeError::Unsupported)?;
        self.answering.insert(permission.request_id.clone());
        let response = match permission.form {
            Some(_) => refused(false),
            None => deny(DECLINED),
        };
        Ok(decision(&permission.request_id, response))
    }
}
