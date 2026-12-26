use sage_acp_core::{MessageFields, NativeRpcReply};
use serde_json::Value;

use super::{
    BridgeError, BridgeEvent, Inbound, Pending, RECENT_STREAMED_MESSAGES, SdkBridge, ToolStart,
    auth_failure, refusal,
};
use super::{commands::available_commands, controls::file_plan};
use crate::sdk::{
    config::{self, SessionSettings},
    tools::ToolSpec,
    tools_result::plan_entries,
};

impl SdkBridge {
    pub(in crate::sdk) fn inbound(&mut self, sdk: &Value) -> Result<Inbound, BridgeError> {
        let mut inbound = Inbound::default();
        let nested = !sdk.get("parent_tool_use_id").is_none_or(Value::is_null);
        let kind = sdk.text("type");
        if !nested && !self.observe_run(sdk, &mut inbound) {
            return Ok(inbound);
        }
        if nested && self.declining {
            return Ok(inbound);
        }
        match kind {
            Some("control_response") => self.control_response(&sdk["response"], &mut inbound)?,
            Some("control_request") => self.control_request(sdk, &mut inbound)?,
            Some("control_cancel_request") => self.withdraw(sdk, &mut inbound)?,
            Some("user") => {
                self.tool_results(sdk, &mut inbound);
                if nested {
                    self.nested(sdk, &mut inbound);
                }
            }
            Some(_) if nested => self.nested(sdk, &mut inbound),
            Some("auth_status") => self.auth_status(sdk, &mut inbound),
            Some("system") => self.system(sdk, &mut inbound),
            Some("stream_event") => self.stream_event(&sdk["event"], &mut inbound),
            Some("tool_progress") => self.tool_progress(sdk, &mut inbound),
            Some("assistant") => self.assistant(sdk, &mut inbound),
            Some("rate_limit_event") => Self::rate_limit(sdk, &mut inbound),
            Some("command_lifecycle") => self.lifecycle(sdk, &mut inbound),
            Some("active_goal") => self.active_goal(sdk),
            Some("result") => self.result(sdk, &mut inbound),
            Some(_) => {}
            None => tracing::warn!("Claude SDK ignored frame missing `type` field"),
        }
        self.continue_stop(&mut inbound);
        Ok(inbound)
    }

    fn control_response(
        &mut self,
        response: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let request_id = response.text("request_id").ok_or(BridgeError::Frame)?;
        let pending = self.answered_request(request_id)?;
        let reply = if response.text("subtype") == Some("success") {
            Ok(response.get("response").unwrap_or(&Value::Null))
        } else {
            Err(response
                .text("error")
                .unwrap_or("Claude Code refused the request"))
        };
        match (pending, reply) {
            (Pending::Initialize | Pending::Session, Err(_)) => {
                inbound.push(BridgeEvent::StartRefused);
            }
            (Pending::Mode(_) | Pending::Option { .. }, Err(_)) => {
                inbound.push(BridgeEvent::ConfigRefused);
            }
            (Pending::Commands, Err(_)) => {
                inbound.push(BridgeEvent::CommandsUpdated(Vec::new()));
            }
            (Pending::Commands, Ok(reply)) => {
                self.catalog_changed(available_commands(reply).unwrap_or_default(), inbound);
            }
            (Pending::Initialize, Ok(reply)) => {
                let Some(settings) =
                    SessionSettings::from_initialize(reply, self.launch_model.as_deref())
                else {
                    inbound.push(BridgeEvent::StartRefused);
                    return Ok(());
                };
                self.commands = available_commands(reply).unwrap_or_else(|_| {
                    tracing::warn!("Claude SDK initialize returned unrecognized command catalog");
                    Vec::new()
                });
                self.goal_support(&self.commands.clone());
                self.settings = Some(settings);
                inbound.push(BridgeEvent::Initialized);
            }
            (Pending::Session, Ok(_)) => {
                if self.settings.is_none() {
                    return Err(BridgeError::Frame);
                }
                let commands = std::mem::take(&mut self.commands);
                inbound.push(BridgeEvent::SessionReady(commands));
            }
            (Pending::Mode(mode), Ok(_)) => {
                let settings = self.settings.as_mut().ok_or(BridgeError::Frame)?;
                settings.mode.clone_from(&mode);
                inbound.push(BridgeEvent::ModeUpdated(mode));
            }
            (Pending::Option { config_id, value }, Ok(_)) => {
                let settings = self.settings.as_mut().ok_or(BridgeError::Frame)?;
                match config_id.as_str() {
                    config::MODE_ID => settings.mode = value,
                    config::MODEL_ID => settings.select_model(&value),
                    config::EFFORT_ID => settings.effort = value,
                    _ => return Err(BridgeError::Frame),
                }
                inbound.push(BridgeEvent::ConfigUpdated(settings.clone()));
            }
            (Pending::Interrupt, Ok(_)) => self.interrupted_idle(inbound),
            (Pending::Withdraw(uuid), reply) => self.withdrawn(&uuid, reply.ok(), inbound),
            (Pending::Barrier, Ok(_)) => Self::controlled(Ok(&Value::Null), inbound),
            (Pending::Restore, Ok(reply)) if reply.get("canRewind").is_none() => {
                inbound.native = Some(NativeRpcReply::Rejected);
            }
            (Pending::Restore, Ok(reply)) if reply.get("filesChanged").is_some() => {
                file_plan(reply, inbound);
            }
            (Pending::Control | Pending::Barrier | Pending::Restore, reply) => {
                Self::controlled(reply, inbound);
            }
            (Pending::Passive(request), reply) => request.answered(reply, inbound),
            (Pending::Fork { config, before }, reply) => {
                self.forked(config.filter(|_| reply.is_ok()), before, inbound);
            }
            (Pending::Interrupt, Err(_)) | (Pending::Abandoned, _) => {}
        }
        Ok(())
    }

    fn control_request(&mut self, sdk: &Value, inbound: &mut Inbound) -> Result<(), BridgeError> {
        let request_id = sdk.text("request_id").ok_or(BridgeError::Frame)?;
        let request = &sdk["request"];
        match request.text("subtype") {
            Some("can_use_tool") => self.can_use_tool(request_id, request, inbound),
            Some("elicitation") => {
                self.elicitation(request_id, request, inbound);
                Ok(())
            }
            _ => {
                let reply = refusal(request_id, "Sage does not serve this request");
                inbound.replies.push(reply);
                Ok(())
            }
        }
    }

    fn stream_event(&mut self, event: &Value, inbound: &mut Inbound) {
        self.observe_artifact_stream_event(event, inbound);
        match event.text("type") {
            Some("message_start") => {
                if let Some(id) = event.pointer("/message/id").and_then(Value::as_str) {
                    if self.streamed.len() >= RECENT_STREAMED_MESSAGES {
                        self.streamed.pop_front();
                    }
                    self.streamed.push_back(id.to_owned());
                }
            }
            Some("content_block_start") => self.stream_tool_block_start(event, inbound),
            Some("content_block_delta") => {
                let delta = &event["delta"];
                match delta.text("type") {
                    Some("text_delta") => {
                        let Some(text) = delta.text("text").filter(|text| !text.is_empty()) else {
                            return;
                        };
                        let block = event.number("index");
                        let item_id = match (self.streamed.back(), block) {
                            (Some(message), Some(block)) => Some(format!("{message}:{block}")),
                            _ => None,
                        };
                        inbound.push(BridgeEvent::Text {
                            item_id,
                            text: text.to_owned(),
                            complete: false,
                        });
                    }
                    Some("thinking_delta") => {
                        let text = delta.text("thinking").unwrap_or("");
                        let estimated_tokens = delta
                            .number("estimated_tokens")
                            .and_then(|n| u32::try_from(n).ok())
                            .filter(|&n| n > 0);
                        if text.is_empty() && estimated_tokens.is_none() {
                            return;
                        }
                        inbound.push(BridgeEvent::Thought {
                            text: text.to_owned(),
                            estimated_tokens,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, sdk: &Value, inbound: &mut Inbound) {
        if let Some(failure) = sdk.text("error").and_then(auth_failure) {
            self.auth_error = Some(failure.to_owned());
        }
        let message = &sdk["message"];
        self.track_context(&message["usage"], inbound);
        let message_id = message.text("id");
        let streamed =
            message_id.is_some_and(|id| self.streamed.iter().any(|streamed| streamed == id));
        for (index, block) in message.list("content").into_iter().flatten().enumerate() {
            match block.text("type") {
                Some("text") if !streamed => {
                    if let Some(text) = block.text("text") {
                        inbound.push(BridgeEvent::Text {
                            item_id: message_id.map(|id| format!("{id}:{index}")),
                            text: text.to_owned(),
                            complete: true,
                        });
                    }
                }
                Some("thinking") if !streamed => {
                    if let Some(t) = block.text("thinking").filter(|s| !s.trim().is_empty()) {
                        inbound.push(BridgeEvent::Thought {
                            text: t.to_owned(),
                            estimated_tokens: None,
                        });
                    }
                }
                Some("tool_use" | "server_tool_use" | "mcp_tool_use") => {
                    self.tool_use(block, sdk.get("tool_use_meta"), inbound)
                }
                Some(
                    "web_search_tool_result"
                    | "web_fetch_tool_result"
                    | "mcp_tool_result"
                    | "code_execution_tool_result"
                    | "bash_code_execution_tool_result"
                    | "text_editor_code_execution_tool_result",
                ) => self.server_tool_result(block, inbound),
                _ => {}
            }
        }
    }

    fn tool_use(&mut self, block: &Value, tool_meta: Option<&Value>, inbound: &mut Inbound) {
        let Some((id, name)) = called_tool(block) else {
            return;
        };
        let input = block.get("input").unwrap_or(&Value::Null);
        if self.tools.contains_key(id)
            || self.subagents.contains_key(id)
            || self.spawn(id, &name, input, inbound)
            || self.task_call(id, &name, input)
        {
            return;
        }
        if let Some(entries) = plan_entries(&name, input) {
            inbound.push(BridgeEvent::Plan(entries));
            return;
        }
        if self.tools.len() >= super::MAX_TRACKED_TOOLS {
            return;
        }
        let display_title = tool_meta
            .and_then(Value::as_array)
            .and_then(|all| all.iter().find(|meta| meta.text("id") == Some(id)))
            .and_then(|meta| super::permission_suggestions::opt_text(meta, "display_name"));
        self.open_tool(id, &name, input, display_title, inbound);
    }

    pub(super) fn open_tool(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
        display_title: Option<String>,
        inbound: &mut Inbound,
    ) {
        let category = ToolSpec::from_call(name, input).category;
        self.tools
            .insert(id.to_owned(), (name.to_owned(), category));
        inbound.push(BridgeEvent::ToolStart(ToolStart {
            id: id.to_owned(),
            name: name.to_owned(),
            input: input.clone(),
            display_title,
            asked_again: false,
        }));
    }
}

pub(super) fn called_tool(block: &Value) -> Option<(&str, String)> {
    let (id, name) = (block.text("id")?, block.text("name")?);
    let server = block
        .text("server_name")
        .filter(|server| !server.is_empty() && block.text("type") == Some("mcp_tool_use"));
    Some(match server {
        Some(server) if !name.starts_with("mcp__") => (id, format!("mcp__{server}__{name}")),
        _ => (id, name.to_owned()),
    })
}
