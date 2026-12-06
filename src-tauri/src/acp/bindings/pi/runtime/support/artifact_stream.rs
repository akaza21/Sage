use serde_json::Value;

use crate::acp::bindings::pi::{AdapterError, AdapterOutput, decode::Record};
use sage_acp_core::artifacts::canonical_artifact_tool_name;

use super::super::PiRuntime;

pub(in crate::acp::bindings::pi::runtime) enum PiArtifactStreamEvent {
    ToolCallStart {
        content_index: u64,
        tool_call_id: String,
        tool_name: &'static str,
    },
    ToolCallDelta {
        content_index: u64,
        delta: String,
    },
    ToolCallEnd {
        content_index: Option<u64>,
        tool_call_id: String,
        tool_name: &'static str,
        arguments: Option<Value>,
    },
    MessageEnd,
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: &'static str,
        args: Option<Value>,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        tool_name: Option<&'static str>,
        args: Option<Value>,
    },
    ToolExecutionEnd {
        tool_call_id: String,
    },
}

fn wire_tool_call_id(value: &Value) -> Option<&str> {
    value
        .get("toolCallId")
        .or_else(|| value.get("tool_call_id"))
        .or_else(|| value.get("id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn wire_tool_name(value: &Value) -> Option<&'static str> {
    value
        .get("toolName")
        .or_else(|| value.get("tool_name"))
        .and_then(Value::as_str)
        .and_then(canonical_artifact_tool_name)
}

fn assistant_content_block<'a>(
    value: &'a Value,
    event: &'a Value,
    content_index: Option<u64>,
) -> Option<&'a Value> {
    if let Some(block) = event.get("toolCall").filter(|v| v.is_object()) {
        return Some(block);
    }
    let idx = usize::try_from(content_index?).ok()?;
    event
        .get("partial")
        .and_then(|partial| partial.get("content"))
        .and_then(Value::as_array)
        .and_then(|items| items.get(idx))
        .or_else(|| {
            value
                .get("message")
                .and_then(|msg| msg.get("content"))
                .and_then(Value::as_array)
                .and_then(|items| items.get(idx))
        })
}

impl PiRuntime {
    pub(in crate::acp::bindings::pi::runtime) fn extract_artifact_stream_event(
        &self,
        record: &Result<Record, AdapterError>,
    ) -> Option<PiArtifactStreamEvent> {
        self.artifact_capability.as_ref()?;
        let Ok(Record::Event { kind, value }) = record else {
            return None;
        };
        match kind.as_str() {
            "message_update" => self.extract_message_update_artifact(value),
            "message_end" => self
                .artifact_stream
                .has_indices()
                .then_some(PiArtifactStreamEvent::MessageEnd),
            "tool_execution_start" => Some(PiArtifactStreamEvent::ToolExecutionStart {
                tool_call_id: wire_tool_call_id(value)?.to_owned(),
                tool_name: wire_tool_name(value)?,
                args: value.get("args").cloned(),
            }),
            "tool_execution_update" => {
                let tool_call_id = wire_tool_call_id(value)?;
                let tool_name = wire_tool_name(value);
                if tool_name.is_none() && !self.artifact_stream.tracks_tool(tool_call_id) {
                    return None;
                }
                Some(PiArtifactStreamEvent::ToolExecutionUpdate {
                    tool_call_id: tool_call_id.to_owned(),
                    tool_name,
                    args: value.get("args").cloned(),
                })
            }
            "tool_execution_end" => {
                let tool_call_id = wire_tool_call_id(value)?;
                if !self.artifact_stream.tracks_tool(tool_call_id)
                    && !self.artifact_stream.was_flushed(tool_call_id)
                {
                    return None;
                }
                Some(PiArtifactStreamEvent::ToolExecutionEnd {
                    tool_call_id: tool_call_id.to_owned(),
                })
            }
            _ => None,
        }
    }

    fn extract_message_update_artifact(&self, value: &Value) -> Option<PiArtifactStreamEvent> {
        let event = value
            .get("assistantMessageEvent")
            .or_else(|| value.get("assistant_message_event"))?;
        let content_index = event
            .get("contentIndex")
            .or_else(|| event.get("content_index"))
            .and_then(Value::as_u64);
        match event.get("type").and_then(Value::as_str)? {
            "toolcall_start" => {
                let content_index = content_index?;
                let block = assistant_content_block(value, event, Some(content_index))?;
                let tool_call_id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())?
                    .to_owned();
                let tool_name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(canonical_artifact_tool_name)?;
                Some(PiArtifactStreamEvent::ToolCallStart {
                    content_index,
                    tool_call_id,
                    tool_name,
                })
            }
            "toolcall_delta" => {
                let content_index = content_index?;
                if !self.artifact_stream.tracks_index(content_index) {
                    return None;
                }
                let delta = event
                    .get("delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())?
                    .to_owned();
                Some(PiArtifactStreamEvent::ToolCallDelta {
                    content_index,
                    delta,
                })
            }
            "toolcall_end" => {
                let block = assistant_content_block(value, event, content_index)?;
                let tool_call_id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())?
                    .to_owned();
                let tool_name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(canonical_artifact_tool_name)?;
                Some(PiArtifactStreamEvent::ToolCallEnd {
                    content_index,
                    tool_call_id,
                    tool_name,
                    arguments: block.get("arguments").cloned(),
                })
            }
            _ => None,
        }
    }

    pub(in crate::acp::bindings::pi::runtime) fn apply_artifact_stream_event(
        &mut self,
        event: Option<PiArtifactStreamEvent>,
        outputs: &[AdapterOutput],
    ) {
        let (Some(event), Some(capability)) = (event, self.artifact_capability.as_deref()) else {
            return;
        };
        let absorbed = || outputs.iter().any(|o| matches!(o, AdapterOutput::Absorbed));
        match event {
            PiArtifactStreamEvent::ToolCallStart {
                content_index,
                tool_call_id,
                tool_name,
            } if absorbed() => {
                self.artifact_stream
                    .start_indexed(content_index, tool_call_id, tool_name);
            }
            PiArtifactStreamEvent::ToolCallDelta {
                content_index,
                delta,
            } if absorbed() => {
                self.artifact_stream
                    .push_indexed_delta(content_index, &delta, capability);
            }
            PiArtifactStreamEvent::ToolCallEnd {
                content_index,
                tool_call_id,
                tool_name,
                arguments,
            } if absorbed() => {
                self.artifact_stream.finish_indexed(
                    content_index,
                    &tool_call_id,
                    tool_name,
                    arguments.as_ref(),
                    capability,
                );
            }
            PiArtifactStreamEvent::MessageEnd => {
                self.artifact_stream.clear_indices();
            }
            PiArtifactStreamEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } if outputs
                .iter()
                .any(|o| matches!(o, AdapterOutput::ToolStarted { .. })) =>
            {
                self.artifact_stream.observe_execution_start(
                    &tool_call_id,
                    tool_name,
                    args.as_ref(),
                    capability,
                );
            }
            PiArtifactStreamEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                args,
            } if outputs
                .iter()
                .any(|o| matches!(o, AdapterOutput::ToolUpdated { .. })) =>
            {
                self.artifact_stream.observe_execution_update(
                    &tool_call_id,
                    tool_name,
                    args.as_ref(),
                    capability,
                );
            }
            PiArtifactStreamEvent::ToolExecutionEnd { tool_call_id }
                if outputs
                    .iter()
                    .any(|o| matches!(o, AdapterOutput::ToolTerminal { .. })) =>
            {
                self.artifact_stream
                    .finish_execution(&tool_call_id, capability);
            }
            _ => {}
        }
    }
}
