use serde_json::{Value, json};

use super::permission_suggestions::{
    ALLOW_EDITS, ALLOW_ONCE, DECLINED, EXIT_PLAN, KEEP_PLANNING, admitted_suggestions,
    allow_updating, always_options, opt_text, refuse, saved_for,
};
pub(super) use super::permission_suggestions::{ANSWER, decision, deny};
use super::{
    AfterAnswer, AlwaysChoice, Asked, BridgeError, BridgeEvent, Inbound, MAX_TRACKED_TOOLS,
    OPEN_APPROVALS, Permission, PermissionAsk, SdkBridge,
};
use crate::option_admitted;
use sage_acp_core::{MessageFields, refused};
use sage_acp_protocol::permissions::PermissionDecision;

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
        let name = request.text("tool_name").ok_or(BridgeError::Frame)?;
        let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
        let mut ask = PermissionAsk {
            tool_name: name.to_owned(),
            title: opt_text(request, "title"),
            display_name: opt_text(request, "display_name"),
            description: opt_text(request, "description"),
            decision_reason: opt_text(request, "decision_reason"),
            blocked_path: opt_text(request, "blocked_path"),
            once: ALLOW_ONCE,
            ..PermissionAsk::default()
        };
        let asked = match name {
            "AskUserQuestion" => super::questions::questions(&input).map(|(form, texts)| {
                ask.once = ANSWER;
                ask.user_input = Some(form);
                Asked::Questions(texts)
            }),
            "ExitPlanMode" => {
                ask.once = EXIT_PLAN[0].0;
                ask.always = vec![AlwaysChoice {
                    id: EXIT_PLAN[1].0.to_owned(),
                    label: EXIT_PLAN[1].1.to_owned(),
                }];
                Some(Asked::PlanExit)
            }
            _ => {
                let rules = request.list("permission_suggestions");
                let rules = rules.map_or_else(Vec::new, |rules| admitted_suggestions(rules));
                ask.always = always_options(&rules);
                Some(Asked::Tool(rules))
            }
        };
        let tool = request
            .text("tool_use_id")
            .map_or_else(|| format!("permission-{request_id}"), str::to_owned);
        let known = self.tools.contains_key(&tool);
        let mut refuse = |why| {
            inbound.replies.push(decision(request_id, deny(why)));
            Ok(())
        };
        let asked = match asked {
            _ if !self.prompted => return refuse(NO_TURN),
            _ if self.declining => return refuse(UNANSWERED),
            _ if self.approvals_full() => return refuse(TOO_MANY),
            None => return refuse(QUESTIONS_UNSUPPORTED),
            _ if !known && self.tools.len() >= MAX_TRACKED_TOOLS => return refuse(TOO_MANY),
            Some(asked) => asked,
        };
        if !known {
            self.open_tool(&tool, name, &input, None, inbound);
        }
        if self.prompt.is_none() {
            inbound.started = true;
            self.approval_turn = true;
        }
        let permission = Permission {
            request_id: request_id.to_owned(),
            asked,
            input,
            tool,
            agent: request.text("agent_id").map(str::to_owned),
            request: request.clone(),
        };
        self.ask(permission, ask, inbound);
        Ok(())
    }

    pub(super) fn approvals_full(&self) -> bool {
        self.permissions.len() + self.answering.len() >= OPEN_APPROVALS
    }

    pub(super) fn ask(
        &mut self,
        permission: Permission,
        ask: PermissionAsk,
        inbound: &mut Inbound,
    ) {
        self.next_permission += 1;
        let wire_id = format!("perm-{}", self.next_permission);
        inbound.push(BridgeEvent::PermissionAsk(Box::new(PermissionAsk {
            wire_id: wire_id.clone(),
            tool_call_id: permission.tool.clone(),
            input: permission.input.clone(),
            ..ask
        })));
        self.permissions.insert(wire_id, permission);
    }

    pub(super) fn withdraw(
        &mut self,
        sdk: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let request_id = sdk.text("request_id").ok_or(BridgeError::Frame)?;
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
            inbound.withdrawn(wire_id, tool_goes_on);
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
            inbound.withdrawn(wire_id, false);
        }
    }

    pub(super) fn decline_open(&mut self, inbound: &mut Inbound) {
        let wires = self.deny_open(inbound);
        for wire_id in wires {
            inbound.withdrawn(wire_id, false);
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
        let response = match permission.asked {
            Asked::Form(_) => refused(false),
            _ if self.interrupted => deny(STOPPED),
            _ => deny(UNANSWERED),
        };
        decision(&permission.request_id, response)
    }

    pub(super) fn withdraw_open(&mut self, inbound: &mut Inbound) {
        let mut in_asked_order: Vec<_> =
            std::mem::take(&mut self.permissions).into_iter().collect();
        in_asked_order.sort_by_key(|(wire_id, _)| wire_id.len());
        for (wire_id, permission) in in_asked_order {
            let outlives_turn = self.outlives_turn(&permission);
            if matches!(permission.asked, Asked::Form(_)) || (outlives_turn && self.interrupted) {
                inbound.replies.push(self.unanswered(&permission));
            } else if outlives_turn {
                self.outlived
                    .push((permission.request_id, permission.request));
            }
            inbound.withdrawn(wire_id, false);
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
            if let BridgeEvent::ToolStart(start) = event {
                start.asked_again = true;
            }
        }
        Ok(Some(inbound))
    }

    pub(super) fn permission_reply(
        &mut self,
        wire_id: &str,
        decided: &PermissionDecision,
    ) -> Result<Value, BridgeError> {
        let response = self
            .permissions
            .get(wire_id)
            .and_then(|permission| permission.response(decided))
            .ok_or(BridgeError::Unsupported)?;
        let permission = self
            .permissions
            .remove(wire_id)
            .ok_or(BridgeError::Unsupported)?;
        let Permission {
            request_id, tool, ..
        } = permission;
        self.answering.insert(request_id.clone());
        if matches!(permission.asked, Asked::Form(_)) {
            if response["action"] == "accept" {
                self.after_answer
                    .insert(request_id.clone(), AfterAnswer::Finish(tool));
            } else {
                self.tools.remove(&tool);
            }
        } else if response["behavior"] == "allow" {
            self.after_answer
                .insert(request_id.clone(), AfterAnswer::Run(tool.clone()));
            self.allowed_tools.insert(tool, permission.agent);
        }
        Ok(decision(&request_id, response))
    }

    pub(super) fn cancel_permission(&mut self, wire_id: &str) -> Result<Value, BridgeError> {
        let permission = self
            .permissions
            .remove(wire_id)
            .ok_or(BridgeError::Unsupported)?;
        self.answering.insert(permission.request_id.clone());
        let response = match permission.asked {
            Asked::Form(_) => refused(false),
            _ => deny(DECLINED),
        };
        Ok(decision(&permission.request_id, response))
    }
}

impl Permission {
    fn response(&self, decided: &PermissionDecision) -> Option<Value> {
        use PermissionDecision::{AllowAlways, AllowOnce, Answer, Ask, Deny};
        let allow = |input: &Value| json!({"behavior": "allow", "updatedInput": input});
        let reason = decided
            .deny_reason()
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && reason.len() <= REASON_MAX_BYTES);
        Some(match (&self.asked, decided) {
            (_, Ask) => return None,
            (Asked::Form(form), Answer(answers)) => super::elicitation::result(form, Some(answers)),
            (Asked::Form(form), AllowOnce | Deny(_)) => super::elicitation::result(form, None),
            (Asked::PlanExit, Deny(_)) => refuse(reason, KEEP_PLANNING),
            (_, Deny(_)) => refuse(reason, DECLINED),
            (Asked::Questions(texts), Answer(answers)) => {
                allow(&super::questions::answered(&self.input, texts, answers))
            }
            (Asked::Questions(_) | Asked::Tool(_), AllowOnce) => allow(&self.input),
            (Asked::PlanExit, AllowOnce) => self.leave_plan(EXIT_PLAN[0].2),
            (Asked::PlanExit, AllowAlways(scope)) => {
                let (id, _, mode) = EXIT_PLAN[1];
                if scope.as_ref().is_some_and(|scope| scope.as_str() != id) {
                    return None;
                }
                self.leave_plan(mode)
            }
            (Asked::Tool(rules), AllowAlways(scope)) => {
                let chosen = always_options(rules).into_iter().find(|option| {
                    scope
                        .as_ref()
                        .is_none_or(|scope| scope.as_str() == option.id)
                })?;
                if !option_admitted(&chosen.id, "allow_always", false) {
                    return None;
                }
                match saved_for(rules, &chosen.id) {
                    rules if rules.is_empty() && chosen.id != ALLOW_EDITS => deny(DECLINED),
                    rules => allow_updating(&self.input, json!(rules)),
                }
            }
            (Asked::Form(_) | Asked::Questions(_), AllowAlways(_))
            | (Asked::Tool(_) | Asked::PlanExit, Answer(_)) => return None,
        })
    }

    fn leave_plan(&self, mode: &str) -> Value {
        allow_updating(
            &self.input,
            json!([{"type": "setMode", "mode": mode, "destination": "session"}]),
        )
    }
}
