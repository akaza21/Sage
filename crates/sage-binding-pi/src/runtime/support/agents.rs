use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bridge::Refusal;
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterRuntimeError, EgressToken, is_agents_tool,
};

use super::super::PiRuntime;
use super::bridge::reply;

const AGENTS_PI_FRAME_BYTES: usize = 131_072;
const MAX_IN_FLIGHT_AGENT_CALLS: usize = 8;
const AGENTS_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub(in crate::runtime) struct PendingAgentCalls {
    tx: SyncSender<(String, String, String)>,
    rx: Receiver<(String, String, String)>,
    in_flight: usize,
}

impl Default for PendingAgentCalls {
    fn default() -> Self {
        let (tx, rx) = mpsc::sync_channel(MAX_IN_FLIGHT_AGENT_CALLS);
        Self {
            tx,
            rx,
            in_flight: 0,
        }
    }
}

impl PendingAgentCalls {
    pub(super) fn has_pending(&self) -> bool {
        self.in_flight > 0
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.has_pending()
            .then(|| Instant::now() + AGENTS_POLL_INTERVAL)
    }

    pub(super) fn drain_ready(
        &mut self,
        is_tool_active: impl Fn(&str) -> bool,
    ) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        let mut egress = Vec::new();
        while let Ok((id, tool_call_id, payload)) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            if !is_tool_active(&tool_call_id) {
                continue;
            }
            egress.push(reply(&id, &payload, EgressToken::protocol_notification())?);
        }
        Ok(egress)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PiAgentsRequest {
    version: u8,
    tool_call_id: String,
    tool: String,
    #[serde(default)]
    args: Value,
}

impl PiRuntime {
    pub(super) fn ingest_agents_bridge(
        &mut self,
        id: &str,
        body: &str,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let error_reply = |message: &str| -> Result<AdapterBatch, AdapterRuntimeError> {
            let payload = serde_json::to_string(&json!({ "ok": false, "error": message }))
                .map_err(|_| AdapterRuntimeError::Frame)?;
            AdapterBatch::new(
                Vec::new(),
                vec![reply(id, &payload, EgressToken::protocol_notification())?],
            )
            .map_err(|_| AdapterRuntimeError::Frame)
        };
        if body.len() > AGENTS_PI_FRAME_BYTES {
            return error_reply(Refusal::TooLarge.message());
        }
        let Ok(request) = serde_json::from_str::<PiAgentsRequest>(body) else {
            return error_reply("Invalid agent tool request payload.");
        };
        if request.version != 1 || !is_agents_tool(&request.tool) {
            return error_reply("Unsupported Sage sub-agent tool call.");
        }
        if !self
            .active_turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains_key(&request.tool_call_id))
        {
            return error_reply("Sub-agent call must match an active tool execution.");
        }
        let Some(capability) = self.agents_capability.as_ref().cloned() else {
            return error_reply("Sage sub-agent tools are unavailable in this session.");
        };
        if self.pending_agents.in_flight >= MAX_IN_FLIGHT_AGENT_CALLS {
            return error_reply("Too many concurrent sub-agent tool calls.");
        }
        let tx = self.pending_agents.tx.clone();
        let reply_id = id.to_owned();
        let tool_call_id = request.tool_call_id;
        let tool = request.tool;
        let args = request.args;
        if std::thread::Builder::new()
            .name("sage-pi-agent-tool".into())
            .spawn(move || {
                let payload = match capability.call(&tool, args) {
                    Ok(result) => {
                        let text = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
                        serde_json::to_string(&json!({ "ok": true, "text": text }))
                            .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"encode failed\"}".into())
                    }
                    Err(err) => serde_json::to_string(&json!({
                        "ok": false,
                        "error": err.message(),
                    }))
                    .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"agent call failed\"}".into()),
                };
                let _ = tx.send((reply_id, tool_call_id, payload));
            })
            .is_err()
        {
            return error_reply("Sub-agent worker unavailable.");
        }
        self.pending_agents.in_flight += 1;
        AdapterBatch::new(Vec::new(), Vec::new()).map_err(|_| AdapterRuntimeError::Frame)
    }
}
