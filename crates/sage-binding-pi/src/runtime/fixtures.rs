use super::{PiRuntime, RequestKind};
use crate::{AdapterOutput, Operation, test_support::deliver};
use sage_acp_core::{adapter::HarnessAdapter, test_support::InterceptingAdapter};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub type SaturatedRefresh = InterceptingAdapter<PiRuntime>;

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
    let filled = Arc::new(Mutex::new(None));
    let slot_filled = Arc::clone(&filled);
    let mut fill_prompt_slot = true;
    let refresh = InterceptingAdapter::new(runtime, move |runtime, frame, resources| {
        if !std::mem::take(&mut fill_prompt_slot) {
            return runtime.ingest(frame, resources);
        }
        let outputs = runtime.translator.ingest(frame.as_bytes()).unwrap();
        assert!(matches!(
            outputs.as_slice(),
            [AdapterOutput::CommandAccepted { command: "prompt" }]
        ));
        let command = runtime
            .begin_one(Operation::GetModels, RequestKind::Models)
            .unwrap();
        *slot_filled.lock().unwrap() = Some(deliver(runtime, command));
        assert_eq!(runtime.translator.pending_count(), 16);
        let digest = sage_acp_core::transport::request_payload_digest(frame).unwrap();
        runtime.translate_outputs(outputs, None, digest, resources)
    });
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
