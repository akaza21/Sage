use std::collections::HashSet;

use serde_json::Value;

use super::{
    BridgeChildEvent, BridgeEvent, BridgeToolFinish, ChildOutcome, Inbound, MAX_TRACKED_TOOLS,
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

fn spawns(name: &str) -> bool {
    matches!(name, "Agent" | "Task")
}

impl SdkBridge {
    pub(super) fn spawn(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
        inbound: &mut Inbound,
    ) -> bool {
        if !spawns(name) || self.subagents.len() >= OPEN_CHILDREN {
            return false;
        }
        let text = |key: &str, max| {
            input
                .get(key)
                .and_then(Value::as_str)
                .and_then(|text| prose(text, max))
        };
        let background = input
            .get("run_in_background")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.subagents.insert(
            id.to_owned(),
            Subagent {
                background,
                ..Subagent::default()
            },
        );
        inbound.children.push(BridgeChildEvent::Spawned {
            key: id.to_owned(),
            label: text("description", 512)
                .or_else(|| text("subagent_type", 512))
                .unwrap_or_default(),
            prompt: text("prompt", 16_384).unwrap_or_default(),
            model: text("model", 256),
        });
        true
    }

    pub(super) fn nested(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(key) = sdk.get("parent_tool_use_id").and_then(Value::as_str) else {
            return;
        };
        let Some(subagent) = self.subagents.get_mut(key) else {
            return;
        };
        if let Some(agent) = sdk.get("agent_id").and_then(Value::as_str) {
            subagent.task_id.get_or_insert_with(|| agent.to_owned());
        }
        let message = &sdk["message"];
        let blocks = message
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        match sdk.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                let message_id = sdk
                    .get("uuid")
                    .or_else(|| message.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("message");
                for (index, block) in blocks.enumerate() {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let Some(text) = block.get("text").and_then(Value::as_str) else {
                                continue;
                            };
                            if self.subagents.get(key).is_some_and(|sub| sub.handed_back) {
                                continue;
                            }
                            if !text.trim().is_empty()
                                && let Some(sub) = self.subagents.get_mut(key)
                            {
                                sub.last_text = Some(text.trim().to_owned());
                            }
                            inbound.children.push(BridgeChildEvent::Text {
                                key: key.to_owned(),
                                item_id: format!("{message_id}:{index}"),
                                text: text.to_owned(),
                            });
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
                            inbound.children.push(BridgeChildEvent::Thought {
                                key: key.to_owned(),
                                item_id: format!("{message_id}:thought:{index}"),
                                text: thinking.to_owned(),
                            });
                        }
                        Some("tool_use") => self.child_tool(key, block, inbound),
                        _ => {}
                    }
                }
            }
            Some("tool_progress") => {
                let Some(id) = sdk.get("tool_use_id").and_then(Value::as_str) else {
                    return;
                };
                if !self.child_tools.contains_key(id) {
                    return;
                }
                if let Some(progress) = sdk
                    .get("summary")
                    .or_else(|| sdk.get("content"))
                    .or_else(|| sdk.get("output"))
                    .and_then(Value::as_str)
                    .and_then(|text| prose(text, 512))
                {
                    inbound.children.push(BridgeChildEvent::ToolProgress {
                        key: key.to_owned(),
                        id: id.to_owned(),
                        progress,
                    });
                }
            }
            Some("user") => {
                for block in blocks {
                    let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                        continue;
                    };
                    if self
                        .subagents
                        .get_mut(key)
                        .is_some_and(|sub| sub.handback_tools.remove(id))
                    {
                        continue;
                    }
                    let Some((_, name)) = self.child_tools.remove(id) else {
                        continue;
                    };
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    inbound.children.push(BridgeChildEvent::ToolFinish {
                        key: key.to_owned(),
                        id: id.to_owned(),
                        name,
                        failed,
                        text: result_text(block.get("content")),
                    });
                }
            }
            _ => {}
        }
    }

    fn child_tool(&mut self, key: &str, block: &Value, inbound: &mut Inbound) {
        let (Some(id), Some(name)) = (
            block.get("id").and_then(Value::as_str),
            block.get("name").and_then(Value::as_str),
        ) else {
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
        self.child_tools
            .insert(id.to_owned(), (key.to_owned(), name.to_owned()));
        inbound.children.push(BridgeChildEvent::ToolStart {
            key: key.to_owned(),
            id: id.to_owned(),
            name: name.to_owned(),
            input: block.get("input").cloned().unwrap_or(Value::Null),
        });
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
        let open: Vec<_> = self
            .child_tools
            .iter()
            .filter(|(_, (owner, _))| owner == key)
            .map(|(id, (_, name))| (id.clone(), name.clone()))
            .collect();
        for (id, name) in open {
            self.child_tools.remove(&id);
            inbound.children.push(BridgeChildEvent::ToolFinish {
                key: key.to_owned(),
                id,
                name,
                failed: true,
                text: None,
            });
        }
        if let Some(report) = subagent.handback_report {
            if subagent.last_text.as_ref() != Some(&report) {
                inbound.children.push(BridgeChildEvent::Text {
                    key: key.to_owned(),
                    item_id: format!("{key}:handback"),
                    text: report,
                });
            }
        } else if subagent.last_text.is_none()
            && outcome == ChildOutcome::Completed
            && let Some(text) = final_text.filter(|t| !t.trim().is_empty())
        {
            inbound.children.push(BridgeChildEvent::Text {
                key: key.to_owned(),
                item_id: format!("{key}:result"),
                text,
            });
        }
        inbound.children.push(BridgeChildEvent::Ended {
            key: key.to_owned(),
            outcome,
        });
    }

    pub(super) fn unfinished_tools(&mut self) -> Vec<BridgeEvent> {
        let mut allowed = std::mem::take(&mut self.allowed_tools);
        allowed.append(&mut self.answered_elsewhere);
        std::mem::take(&mut self.tools)
            .into_iter()
            .filter_map(|(tool, (name, _))| {
                let delegated = allowed
                    .get(&tool)
                    .and_then(|agent| self.asking_subagent(agent.as_deref(), &tool))
                    .is_some_and(|(_, subagent)| subagent.background);
                if self.interrupted && !delegated {
                    return None;
                }
                Some(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish::empty(
                    tool, name, !delegated,
                ))))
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
                    .and_then(|(owner, _)| self.subagents.get_key_value(owner))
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
        let is_async_flag = output
            .and_then(|output| output.get("isAsync"))
            .and_then(Value::as_bool)
            == Some(true);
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
        let field = |key: &str| sdk.get(key).and_then(Value::as_str);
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
    let value = input?;
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    let map = value.as_object()?;
    for key in [
        "report", "summary", "result", "output", "message", "text", "content",
    ] {
        if let Some(text) = map.get(key).and_then(Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let parts: Vec<String> = map
        .iter()
        .filter_map(|(k, v)| {
            let text = v.as_str()?.trim();
            (!text.is_empty()).then(|| format!("{k}: {text}"))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}
