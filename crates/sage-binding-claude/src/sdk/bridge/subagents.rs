use sage_acp_core::MessageFields;
use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::{
    BridgeEvent, BridgeToolFinish, ChildEvent, ChildOutcome, Inbound, MAX_TRACKED_TOOLS,
    Permission, SdkBridge, notices::prose,
};
use crate::OPEN_CHILDREN;
use crate::sdk::tools_result::result_text;

#[derive(Debug, Default)]
pub(super) struct Subagent {
    task_id: Option<String>,
    background: bool,
    last_text: Option<String>,
    handed_back: bool,
    handback_report: Option<String>,
    handback_tools: HashSet<String>,
}

impl SdkBridge {
    pub(super) fn spawn(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
        inbound: &mut Inbound,
    ) -> bool {
        if !matches!(name, "Agent" | "Task") || self.subagents.len() >= OPEN_CHILDREN {
            return false;
        }
        let text = |key: &str, max| input.text(key).and_then(|text| prose(text, max));
        self.subagents.insert(
            id.to_owned(),
            Subagent {
                background: input.flag("run_in_background") == Some(true),
                ..Subagent::default()
            },
        );
        let spawned = ChildEvent::Spawned {
            label: text("description", 512)
                .or_else(|| text("subagent_type", 512))
                .unwrap_or_default(),
            prompt: text("prompt", 16_384).unwrap_or_default(),
            model: text("model", 256),
        };
        inbound.child(id, spawned);
        true
    }

    pub(super) fn nested(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(key) = sdk.text("parent_tool_use_id") else {
            return;
        };
        let Some(subagent) = self.subagents.get_mut(key) else {
            return;
        };
        if let Some(agent) = sdk.text("agent_id") {
            subagent.task_id.get_or_insert_with(|| agent.to_owned());
        }
        let message = &sdk["message"];
        let blocks = message.list("content").into_iter().flatten();
        match sdk.text("type") {
            Some("assistant") => {
                let message_id = sdk
                    .get("uuid")
                    .or_else(|| message.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("message");
                for (index, block) in blocks.enumerate() {
                    match block.text("type") {
                        Some("text") => {
                            let Some(text) = block.text("text") else {
                                continue;
                            };
                            let Some(sub) =
                                self.subagents.get_mut(key).filter(|sub| !sub.handed_back)
                            else {
                                continue;
                            };
                            if !text.trim().is_empty() {
                                sub.last_text = Some(text.trim().to_owned());
                            }
                            let said = ChildEvent::Text {
                                item_id: format!("{message_id}:{index}"),
                                text: text.to_owned(),
                            };
                            inbound.child(key, said);
                        }
                        Some("thinking") => {
                            let Some(thinking) = block
                                .get("thinking")
                                .or_else(|| block.get("text"))
                                .and_then(Value::as_str)
                                .filter(|text| !text.trim().is_empty())
                            else {
                                continue;
                            };
                            let thought = ChildEvent::Thought {
                                item_id: format!("{message_id}:thought:{index}"),
                                text: thinking.to_owned(),
                            };
                            inbound.child(key, thought);
                        }
                        Some("tool_use") => self.child_tool(key, block, inbound),
                        _ => {}
                    }
                }
            }
            Some("tool_progress") => {
                let Some(id) = sdk
                    .text("tool_use_id")
                    .filter(|id| self.child_tools.contains_key(*id))
                else {
                    return;
                };
                if let Some(progress) = sdk
                    .get("summary")
                    .or_else(|| sdk.get("content"))
                    .or_else(|| sdk.get("output"))
                    .and_then(Value::as_str)
                    .and_then(|text| prose(text, 512))
                {
                    let id = id.to_owned();
                    inbound.child(key, ChildEvent::ToolProgress { id, progress });
                }
            }
            Some("user") => {
                for block in blocks {
                    let Some(id) = block.text("tool_use_id") else {
                        continue;
                    };
                    let handback = self
                        .subagents
                        .get_mut(key)
                        .is_some_and(|sub| sub.handback_tools.remove(id));
                    if handback || self.child_tools.remove(id).is_none() {
                        continue;
                    }
                    let finished = ChildEvent::ToolFinish {
                        id: id.to_owned(),
                        failed: block.flag("is_error") == Some(true),
                        text: result_text(block.get("content")),
                    };
                    inbound.child(key, finished);
                }
            }
            _ => {}
        }
    }

    fn child_tool(&mut self, key: &str, block: &Value, inbound: &mut Inbound) {
        let (Some(id), Some(name)) = (block.text("id"), block.text("name")) else {
            return;
        };
        if name == "SubagentHandback" {
            if let Some(sub) = self.subagents.get_mut(key) {
                sub.handed_back = true;
                sub.handback_tools.insert(id.to_owned());
                if let Some(report) = extract_handback_report(block.get("input")) {
                    sub.handback_report = Some(report);
                }
            }
            return;
        }
        if self.child_tools.len() >= MAX_TRACKED_TOOLS || self.child_tools.contains_key(id) {
            return;
        }
        self.child_tools.insert(id.to_owned(), key.to_owned());
        let start = ChildEvent::ToolStart {
            id: id.to_owned(),
            name: name.to_owned(),
            input: block.get("input").cloned().unwrap_or(Value::Null),
        };
        inbound.child(key, start);
    }

    pub(super) fn end_child(
        &mut self,
        key: &str,
        outcome: ChildOutcome,
        final_text: Option<String>,
        inbound: &mut Inbound,
    ) {
        self.withdraw_subagent(key, inbound);
        let Some(subagent) = self.subagents.remove(key) else {
            return;
        };
        let (open, others): (BTreeMap<_, _>, _) = std::mem::take(&mut self.child_tools)
            .into_iter()
            .partition(|(_, owner)| owner == key);
        self.child_tools = others;
        for id in open.into_keys() {
            let cut_off = ChildEvent::ToolFinish {
                id,
                failed: true,
                text: None,
            };
            inbound.child(key, cut_off);
        }
        let last = match subagent.handback_report {
            Some(report) => (subagent.last_text.as_ref() != Some(&report))
                .then(|| (format!("{key}:handback"), report)),
            None if subagent.last_text.is_none() && outcome == ChildOutcome::Completed => {
                final_text
                    .filter(|text| !text.trim().is_empty())
                    .map(|text| (format!("{key}:result"), text))
            }
            None => None,
        };
        if let Some((item_id, text)) = last {
            inbound.child(key, ChildEvent::Text { item_id, text });
        }
        inbound.child(key, ChildEvent::Ended(outcome));
    }

    pub(super) fn unfinished_tools(&mut self) -> Vec<BridgeEvent> {
        let mut allowed = std::mem::take(&mut self.allowed_tools);
        allowed.append(&mut self.answered_elsewhere);
        std::mem::take(&mut self.tools)
            .into_keys()
            .filter_map(|tool| {
                let delegated = allowed
                    .get(&tool)
                    .and_then(|agent| self.asking_subagent(agent.as_deref(), &tool))
                    .is_some_and(|(_, subagent)| subagent.background);
                if self.interrupted && !delegated {
                    return None;
                }
                Some(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish {
                    id: tool,
                    failed: !delegated,
                    ..BridgeToolFinish::default()
                })))
            })
            .collect()
    }

    pub(super) fn outlives_turn(&self, permission: &Permission) -> bool {
        self.asking_subagent(permission.agent.as_deref(), &permission.tool)
            .map_or(permission.agent.is_some(), |(_, subagent)| {
                subagent.background
            })
    }

    pub(super) fn asking_subagent(
        &self,
        agent: Option<&str>,
        tool: &str,
    ) -> Option<(&String, &Subagent)> {
        agent
            .and_then(|agent| {
                self.subagents
                    .iter()
                    .find(|(_, subagent)| subagent.task_id.as_deref() == Some(agent))
            })
            .or_else(|| {
                self.child_tools
                    .get(tool)
                    .and_then(|owner| self.subagents.get_key_value(owner))
            })
    }

    pub(super) fn end_children(&mut self, inbound: &mut Inbound) {
        let open: Vec<_> = self
            .subagents
            .iter()
            .filter(|(_, subagent)| !subagent.background)
            .map(|(key, _)| key.clone())
            .collect();
        for key in open {
            self.end_child(&key, ChildOutcome::Stopped, None, inbound);
        }
    }

    pub(super) fn keeps_open_after_launch(
        &mut self,
        key: &str,
        output: Option<&Value>,
        content_text: Option<&str>,
    ) -> bool {
        let Some(subagent) = self.subagents.get_mut(key) else {
            return false;
        };
        let field = |name: &str| output.and_then(|output| output.get(name)?.as_str());
        let async_status = matches!(
            field("status"),
            Some("async_launched" | "backgrounded" | "running" | "in_progress")
        );
        let is_async_flag = output.and_then(|output| output.flag("isAsync")) == Some(true);
        let async_text = content_text.is_some_and(|text| text.contains("Async agent launched"));
        if async_status || is_async_flag || async_text {
            subagent.background = true;
            if let Some(agent) = field("agentId").or_else(|| field("taskId")) {
                subagent.task_id.get_or_insert_with(|| agent.to_owned());
            }
        }
        subagent.background
    }

    pub(super) fn subagent_task(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let field = |key: &str| sdk.text(key);
        let Some(task_id) = field("task_id") else {
            return;
        };
        let key = field("tool_use_id")
            .filter(|key| self.subagents.contains_key(*key))
            .map(str::to_owned)
            .or_else(|| {
                self.subagents
                    .iter()
                    .find(|(_, subagent)| subagent.task_id.as_deref() == Some(task_id))
                    .map(|(key, _)| key.clone())
            });
        let Some(key) = key else {
            return;
        };
        let backgrounded = sdk
            .get("is_backgrounded")
            .or_else(|| sdk["patch"].get("is_backgrounded"))
            .and_then(Value::as_bool)
            == Some(true);
        if let Some(subagent) = self.subagents.get_mut(&key) {
            subagent.task_id = Some(task_id.to_owned());
            subagent.background |= backgrounded;
        }
        if field("subtype") != Some("task_notification") {
            return;
        }
        let final_text =
            result_text(sdk.get("result")).or_else(|| field("summary").map(str::to_owned));
        self.end_child(
            &key,
            ChildOutcome::settled(field("status")),
            final_text,
            inbound,
        );
    }
}

fn extract_handback_report(input: Option<&Value>) -> Option<String> {
    let told = |value: &Value| {
        let text = value.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let input = input?;
    if input.is_string() {
        return told(input);
    }
    let map = input.as_object()?;
    let named = [
        "report", "summary", "result", "output", "message", "text", "content",
    ];
    if let Some(text) = named.iter().find_map(|key| told(map.get(*key)?)) {
        return Some(text);
    }
    let parts: Vec<String> = map
        .iter()
        .filter_map(|(key, value)| Some(format!("{key}: {}", told(value)?)))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}
