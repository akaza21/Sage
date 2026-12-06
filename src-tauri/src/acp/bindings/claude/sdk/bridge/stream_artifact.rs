use serde_json::Value;

use super::{BridgeEvent, Inbound, SdkBridge};

impl SdkBridge {
    pub(super) fn observe_artifact_stream_event(&mut self, event: &Value, inbound: &mut Inbound) {
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => self.streaming_artifact_tools.clear(),
            Some("content_block_start") => {
                let block = &event["content_block"];
                if block.get("type").and_then(Value::as_str) == Some("tool_use")
                    && let (Some(index), Some(id), Some(name)) = (
                        event.get("index").and_then(Value::as_u64),
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                    )
                    && sage_acp_core::artifacts::canonical_artifact_tool_name(name).is_some()
                    && self.streaming_artifact_tools.len() < 8
                {
                    self.streaming_artifact_tools.insert(index, id.to_owned());
                    inbound.events.push(BridgeEvent::ToolInputStart {
                        id: id.to_owned(),
                        name: name.to_owned(),
                    });
                }
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                if delta.get("type").and_then(Value::as_str) == Some("input_json_delta")
                    && let (Some(index), Some(partial_json)) = (
                        event.get("index").and_then(Value::as_u64),
                        delta.get("partial_json").and_then(Value::as_str),
                    )
                    && !partial_json.is_empty()
                    && let Some(id) = self.streaming_artifact_tools.get(&index)
                {
                    inbound.events.push(BridgeEvent::ToolInputDelta {
                        id: id.clone(),
                        partial_json: partial_json.to_owned(),
                    });
                }
            }
            Some("content_block_stop") => {
                if let Some(index) = event.get("index").and_then(Value::as_u64)
                    && let Some(id) = self.streaming_artifact_tools.remove(&index)
                {
                    inbound.events.push(BridgeEvent::ToolInputStop { id });
                }
            }
            _ => {}
        }
    }
}
