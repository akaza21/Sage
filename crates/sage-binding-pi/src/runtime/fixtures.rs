use super::{PiRuntime, RequestKind};
use crate::{AdapterOutput, Operation, test_support::deliver};
use sage_acp_core::adapter::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, EgressToken, HarnessAdapter, ResourceMapper,
};
use sage_acp_core::transport::Frame;
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub struct SaturatedRefresh {
    runtime: PiRuntime,
    fill_prompt_slot: bool,
    filled: Arc<Mutex<Option<Value>>>,
}

impl HarnessAdapter for SaturatedRefresh {
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.runtime.capabilities()
    }
    fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        self.runtime.session_config()
    }
    fn config_pending(&self) -> bool {
        self.runtime.config_pending()
    }
    fn configure(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.runtime.configure(intent)
    }
    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.runtime.command(command)
    }
    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if !std::mem::take(&mut self.fill_prompt_slot) {
            return self.runtime.ingest(frame, resources);
        }
        let outputs = self.runtime.translator.ingest(frame.as_bytes()).unwrap();
        assert!(matches!(
            outputs.as_slice(),
            [AdapterOutput::CommandAccepted { command: "prompt" }]
        ));
        let command = self
            .runtime
            .begin_one(Operation::GetModels, RequestKind::Models)
            .unwrap();
        *self.filled.lock().unwrap() = Some(deliver(&mut self.runtime, command));
        assert_eq!(self.runtime.translator.pending_count(), 16);
        let digest = sage_acp_core::transport::request_payload_digest(frame).unwrap();
        self.runtime
            .translate_outputs(outputs, None, digest, resources)
    }
    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        self.runtime.commit_mandatory_egress(token)
    }
    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        self.runtime.resolve_egress(token, resolution)
    }
    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        self.runtime.unfinished_replies()
    }
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.runtime.held_batch()
    }
    fn adopt_turn(
        &mut self,
        client_message_id: sage_acp_protocol::contract::RequiredText<512>,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.runtime.adopt_turn(client_message_id, resources)
    }
    fn harness_turn_mode(&self) -> Option<&'static str> {
        self.runtime.harness_turn_mode()
    }
    fn answers_delivered(
        &mut self,
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.runtime.answers_delivered(resources)
    }
    fn decline_turn(&mut self) -> Result<Vec<AdapterEgress>, AdapterRuntimeError> {
        self.runtime.decline_turn()
    }
}

pub fn saturated(
    mut runtime: PiRuntime,
) -> (SaturatedRefresh, Vec<Value>, Arc<Mutex<Option<Value>>>) {
    runtime.refresh_thinking_after_model = true;
    let pending = (0..15)
        .map(|_| {
            let command = runtime
                .begin_one(Operation::GetModels, RequestKind::Models)
                .unwrap();
            deliver(&mut runtime, command)
        })
        .collect();
    let filled = Arc::default();
    let refresh = SaturatedRefresh {
        runtime,
        fill_prompt_slot: true,
        filled: Arc::clone(&filled),
    };
    (refresh, pending, filled)
}

pub fn pending_replies(runtime: &mut PiRuntime) -> Vec<Vec<u8>> {
    let levels = runtime.begin_thinking_discovery().unwrap();
    let levels = deliver(runtime, levels);
    let model = runtime
        .begin_one(
            Operation::SetModel {
                provider: "openai".into(),
                id: "gpt".into(),
            },
            RequestKind::SetModel,
        )
        .unwrap();
    let model = deliver(runtime, model);
    let thinking = runtime
        .begin_one(
            Operation::SetThinkingLevel {
                level: "off".into(),
            },
            RequestKind::SetThinkingLevel,
        )
        .unwrap();
    let thinking = deliver(runtime, thinking);
    vec![
        reply(&thinking, Value::Null),
        reply(&model, json!({"provider":"openai","id":"gpt","name":"GPT"})),
        reply(&levels, json!({"levels":["off","high"]})),
    ]
}

fn reply(command: &Value, data: Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&json!({"type":"response","id":command["id"],"command":command["type"],"success":true,"data":data})).unwrap();
    bytes.push(b'\n');
    bytes
}
