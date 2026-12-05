//! Direct translation from Claude Code's native `stream-json` wire frames
//! into typed `Inbound` events without any intermediate ACP JSON envelope.

use serde_json::{Value, json};

use super::{
    AuthFailureKind, BridgeError, BridgeEvent, Inbound, Pending, RECENT_STREAMED_MESSAGES,
    SdkBridge,
};
use crate::acp::bindings::claude::sdk::{
    config::{self, SessionSettings},
    tools::{ToolSpec, command_exit_code, plan_entries, result_images, result_text},
};
use sage_acp_protocol::intent::ToolCategory;
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

const UNKNOWN_MODE: &str = "Claude Code started in a permission mode Sage does not offer.";

impl SdkBridge {
    pub(in crate::acp::bindings::claude::sdk) fn inbound(
        &mut self,
        sdk: &Value,
    ) -> Result<Inbound, BridgeError> {
        let mut inbound = Inbound::default();
        let nested = !sdk.get("parent_tool_use_id").is_none_or(Value::is_null);
        let kind = sdk.get("type").and_then(Value::as_str);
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
            // Results still finish the rows a subagent's approvals opened.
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
            None => return Err(BridgeError::Frame),
        }
        self.continue_stop(&mut inbound);
        Ok(inbound)
    }

    fn control_response(
        &mut self,
        response: &Value,
        inbound: &mut Inbound,
    ) -> Result<(), BridgeError> {
        let request_id = response
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or(BridgeError::Frame)?;
        let pending = self.answered_request(request_id)?;
        if response.get("subtype").and_then(Value::as_str) != Some("success") {
            let message = response
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Claude Code refused the request");
            if let Some(kind) = pending.failed_kind() {
                inbound.events.push(BridgeEvent::PendingFailed {
                    pending: kind,
                    message: message.to_owned(),
                });
                return Ok(());
            }
            match &pending {
                Pending::Commands => inbound
                    .events
                    .push(BridgeEvent::CommandsUpdated(Vec::new())),
                Pending::Control | Pending::Barrier | Pending::Restore => {
                    Self::controlled(Err(message), inbound);
                }
                Pending::Passive(request) => request.answered(Err(message), inbound),
                Pending::Fork(_) => self.forked(None, inbound),
                Pending::ForkAt(_, turn) => self.forked_at(None, turn.as_str(), inbound),
                Pending::Withdraw(uuid) => self.withdrawn(uuid, None, inbound),
                _ => {}
            }
            return Ok(());
        }
        let reply = response.get("response").unwrap_or(&Value::Null);
        match pending {
            Pending::Commands => {
                let commands = super::commands::available_commands(reply).unwrap_or_default();
                let event = self.catalog_update(commands);
                inbound.events.push(event);
            }
            Pending::Initialize => {
                let Some(settings) =
                    SessionSettings::from_initialize(reply, self.launch_model.as_deref())
                else {
                    inbound.events.push(BridgeEvent::PendingFailed {
                        pending: super::FailedPending::Initialize,
                        message: UNKNOWN_MODE.to_owned(),
                    });
                    return Ok(());
                };
                let commands =
                    super::commands::available_commands(reply).map_err(|_| BridgeError::Frame)?;
                self.goal_support(&commands);
                self.commands = commands.clone();
                self.settings = Some(settings.clone());
                inbound
                    .events
                    .push(BridgeEvent::Initialized { settings, commands });
            }
            Pending::Session => {
                if self.settings.is_none() {
                    return Err(BridgeError::Frame);
                }
                let commands = std::mem::take(&mut self.commands);
                inbound.events.push(BridgeEvent::SessionReady { commands });
            }
            Pending::Mode(mode) => {
                let settings = self.settings.as_mut().ok_or(BridgeError::Frame)?;
                settings.mode.clone_from(&mode);
                inbound.events.push(BridgeEvent::ModeUpdated(mode));
            }
            Pending::Option { config_id, value } => {
                let settings = self.settings.as_mut().ok_or(BridgeError::Frame)?;
                match config_id.as_str() {
                    config::MODE_ID => settings.mode = value,
                    config::MODEL_ID => settings.select_model(&value),
                    config::EFFORT_ID => settings.effort = value,
                    _ => return Err(BridgeError::Frame),
                }
                inbound
                    .events
                    .push(BridgeEvent::ConfigUpdated(settings.clone()));
            }
            Pending::Interrupt => self.interrupted_idle(inbound),
            Pending::Withdraw(uuid) => self.withdrawn(&uuid, Some(reply), inbound),
            Pending::Control => Self::controlled(Ok(reply), inbound),
            Pending::Barrier => Self::controlled(Ok(&Value::Null), inbound),
            Pending::Restore => super::controls::file_plan(reply, inbound),
            Pending::Passive(request) => request.answered(Ok(reply), inbound),
            Pending::Abandoned => {}
            Pending::Fork(config) => self.forked(config.as_deref(), inbound),
            Pending::ForkAt(config, turn) => {
                self.forked_at(config.as_deref(), turn.as_str(), inbound)
            }
        }
        Ok(())
    }

    /// Sage answers every control request it does not serve with an error, so
    /// Claude Code never waits on it.
    fn control_request(&mut self, sdk: &Value, inbound: &mut Inbound) -> Result<(), BridgeError> {
        let request_id = sdk
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or(BridgeError::Frame)?;
        let request = &sdk["request"];
        match request.get("subtype").and_then(Value::as_str) {
            Some("can_use_tool") => self.can_use_tool(request_id, request, inbound),
            Some("elicitation") => {
                self.elicitation(request_id, request, inbound);
                Ok(())
            }
            _ => {
                inbound.replies.push(json!({
                    "type": "control_response",
                    "response": {"subtype": "error", "request_id": request_id, "error": "Sage does not serve this request"},
                }));
                Ok(())
            }
        }
    }

    fn stream_event(&mut self, event: &Value, inbound: &mut Inbound) {
        self.observe_artifact_stream_event(event, inbound);
        match event.get("type").and_then(Value::as_str) {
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
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        let Some(text) = delta
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|text| !text.is_empty())
                        else {
                            return;
                        };
                        let block = event.get("index").and_then(Value::as_u64);
                        let item_id = match (self.streamed.back(), block) {
                            (Some(message), Some(block)) => Some(format!("{message}:{block}")),
                            _ => None,
                        };
                        inbound.events.push(BridgeEvent::Text {
                            item_id,
                            text: text.to_owned(),
                            complete: false,
                        });
                    }
                    Some("thinking_delta") => {
                        let Some(text) = delta
                            .get("thinking")
                            .and_then(Value::as_str)
                            .filter(|text| !text.is_empty())
                        else {
                            return;
                        };
                        inbound.events.push(BridgeEvent::Thought {
                            text: text.to_owned(),
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Its text already streamed unless Claude Code produced it itself (errors such as a sign-in
    /// failure).
    fn assistant(&mut self, sdk: &Value, inbound: &mut Inbound) {
        if let Some(kind) = sdk
            .get("error")
            .and_then(Value::as_str)
            .and_then(AuthFailureKind::parse)
        {
            self.auth_error = Some(kind);
        }
        let message = &sdk["message"];
        self.track_context(&message["usage"], inbound);
        let streamed = message
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| self.streamed.iter().any(|streamed| streamed == id));
        let message_id = message.get("id").and_then(Value::as_str);
        for (index, block) in message
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            match block.get("type").and_then(Value::as_str) {
                Some("text") if !streamed => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        inbound.events.push(BridgeEvent::Text {
                            item_id: message_id.map(|id| format!("{id}:{index}")),
                            text: text.to_owned(),
                            complete: true,
                        });
                    }
                }
                Some("tool_use" | "server_tool_use" | "mcp_tool_use") => {
                    self.tool_use(block, inbound)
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

    fn server_tool_result(&mut self, block: &Value, inbound: &mut Inbound) {
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
        let Some(name) = self.tools.remove(id) else {
            return;
        };
        let content = block.get("content");
        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true)
            || content
                .and_then(|c| c.get("type"))
                .and_then(Value::as_str)
                .is_some_and(|t| t.ends_with("_error"));
        let text = result_text(content).or_else(|| {
            content
                .and_then(|c| c.get("stdout").or_else(|| c.get("error_code")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        let images = result_images(content);
        inbound.events.push(BridgeEvent::ToolFinish {
            id: id.to_owned(),
            name,
            failed,
            text,
            exit_code: content
                .and_then(|c| c.get("return_code"))
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
            original_file: None,
            images,
        });
    }

    fn tool_use(&mut self, block: &Value, inbound: &mut Inbound) {
        let (Some(id), Some(name)) = (
            block.get("id").and_then(Value::as_str),
            block.get("name").and_then(Value::as_str),
        ) else {
            return;
        };
        let input = block.get("input").unwrap_or(&Value::Null);
        if self.tools.contains_key(id) || self.subagents.contains_key(id) {
            return;
        }
        if self.spawn(id, name, input, inbound) {
            return;
        }
        if self.task_call(id, name, input) {
            return;
        }
        if let Some(entries) = plan_entries(name, input) {
            inbound.events.push(BridgeEvent::Plan(entries));
            return;
        }
        if self.tools.len() >= super::MAX_TRACKED_TOOLS {
            return;
        }
        self.tools.insert(id.to_owned(), name.to_owned());
        inbound.events.push(BridgeEvent::ToolStart {
            id: id.to_owned(),
            name: name.to_owned(),
            input: input.clone(),
        });
    }

    fn tool_results(&mut self, sdk: &Value, inbound: &mut Inbound) {
        for block in sdk["message"]
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
            let status = if failed { "failed" } else { "completed" };
            if self.subagents.contains_key(id) {
                let text = result_text(block.get("content"));
                if !self.keeps_open_after_launch(id, sdk.get("tool_use_result"), text.as_deref()) {
                    let outcome = super::ChildOutcome::settled(Some(status));
                    self.end_child(id, outcome, text, inbound);
                }
                continue;
            }
            if self.task_result(id, failed, sdk.get("tool_use_result"), inbound) {
                continue;
            }
            let Some(name) = self.tools.remove(id) else {
                continue;
            };
            if failed && self.interrupted {
                continue;
            }
            let category = ToolSpec::from_call(&name, &Value::Null).category;
            let raw_text = result_text(block.get("content"));
            let images = result_images(block.get("content"));
            let original_file = (!failed && category == ToolCategory::Edit)
                .then(|| {
                    sdk.pointer("/tool_use_result/originalFile")
                        .and_then(Value::as_str)
                        .filter(|text| text.len() <= DIFF_SIDE_BYTES_MAX)
                        .map(str::to_owned)
                })
                .flatten();
            let exit_code = raw_text
                .as_deref()
                .filter(|_| failed && category == ToolCategory::Execute)
                .and_then(command_exit_code);
            let text = raw_text.filter(|_| failed || category != ToolCategory::Edit);
            inbound.events.push(BridgeEvent::ToolFinish {
                id: id.to_owned(),
                name,
                failed,
                text,
                exit_code,
                original_file,
                images,
            });
        }
    }
}
