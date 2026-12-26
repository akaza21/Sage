use crate::PiRuntime;
mod bridge;
mod fork;
mod titles;

pub use bridge::*;
pub use fork::*;
use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, EgressResolution, Frame,
    HarnessAdapter, IncrementalFrameDecoder, ResourceMapper,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RuntimeEpoch, SageAgentSessionId, SageRootId, SageServerRequestId},
    intent::{SafeResourceRef, UnavailableResourceReason},
    lifecycle::ToolState,
    permissions::PermissionDecision,
};
use serde_json::{Value, json};
pub use titles::*;

pub struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(&self, path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        if path == r"C:\repo\src\lib.rs" {
            return SafeResourceRef::new(SageRootId::parse("root-pi").unwrap(), "src/lib.rs")
                .map_err(|_| UnavailableResourceReason::Unsupported);
        }
        Err(UnavailableResourceReason::Unsupported)
    }
}

pub fn fixture_runtime(epoch: u64) -> PiRuntime {
    PiRuntime::fixture(
        RuntimeEpoch::new(epoch).expect("epoch"),
        SageAgentSessionId::parse(format!("session-pi-{epoch}")).expect("session"),
    )
}

pub fn frame(value: Value) -> Frame {
    let mut bytes = serde_json::to_vec(&value).expect("json");
    bytes.push(b'\n');
    let mut decoder = IncrementalFrameDecoder::new();
    let mut frame = None;
    for chunk in bytes.chunks(8_192) {
        let next = decoder.push_chunk(chunk).expect("valid frame");
        assert!(frame.is_none());
        frame = next.or(frame);
    }
    frame.expect("complete frame")
}

pub fn request(egress: &AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).expect("request json")
}

pub fn deliver(runtime: &mut impl HarnessAdapter, egress: AdapterEgress) -> Value {
    let value = request(&egress);
    let token = egress.into_token();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queued");
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .expect("written");
    value
}

pub fn opened() -> Value {
    json!({"sessionId":"pi-session-1"})
}

pub fn response(request: &Value, data: Value) -> Frame {
    frame(json!({
        "type":"response",
        "id":request["id"],
        "command":request["type"],
        "success":true,
        "data":data
    }))
}

pub fn initialize(runtime: &mut PiRuntime) {
    initialize_with(
        runtime,
        json!({"model":{"provider":"openai","id":"gpt","name":"GPT"},"thinkingLevel":"high"}),
    );
}

pub fn initialize_with(runtime: &mut impl HarnessAdapter, state_data: Value) {
    let state = runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize");
    assert_eq!(request(&state)["type"], "get_state");
    let state = deliver(runtime, state);
    let batch = runtime
        .ingest(&response(&state, state_data), &Mapper)
        .expect("state response");
    assert!(batch.events().is_empty());
    let mut egress = batch.into_parts().1;
    assert_eq!(egress.len(), 1);
    let models = deliver(runtime, egress.remove(0));
    let batch = runtime
        .ingest(
            &response(
                &models,
                json!({"models":[{"provider":"openai","id":"gpt","name":"GPT","contextWindow":200000}]}),
            ),
            &Mapper,
        )
        .expect("models response");
    let [
        AdapterEvent::Initialized { capabilities },
        AdapterEvent::Models { models, .. },
    ] = batch.events()
    else {
        panic!("initialized with models: {:?}", batch.events())
    };
    assert_eq!(runtime.capabilities().as_ref(), Some(capabilities));
    assert_eq!(models.iter().filter(|model| model.is_default).count(), 1);
}

pub fn ready(runtime: &mut PiRuntime) {
    initialize(runtime);
    let new_session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: None,
        })
        .expect("new session");
    let value = deliver(runtime, new_session);
    let batch = runtime
        .ingest(&response(&value, opened()), &Mapper)
        .expect("session response");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::SessionReady { .. }]
    ));
    assert!(batch.egress().is_empty());
    let levels = runtime
        .begin_thinking_discovery()
        .expect("post-activation thinking discovery")
        .expect("thinking levels request");
    let levels = deliver(runtime, levels);
    assert_eq!(levels["type"], "get_available_thinking_levels");
    let batch = runtime
        .ingest(
            &response(&levels, json!({"levels":["off","high"]})),
            &Mapper,
        )
        .expect("levels response");
    assert!(matches!(batch.events(), [AdapterEvent::IgnoredDuplicate]));
    assert!(batch.egress().is_empty());
}

pub fn running(runtime: &mut PiRuntime) {
    let prompt = runtime
        .command(sage_acp_core::test_support::prompt_command(
            "Inspect read-only",
            "client-pi-1",
            SessionAccessMode::ReadOnly,
        ))
        .expect("prompt");
    let value = deliver(runtime, prompt);
    runtime
        .ingest(&response(&value, Value::Null), &Mapper)
        .expect("prompt response");
    let batch = runtime
        .ingest(&frame(json!({"type":"agent_start"})), &Mapper)
        .expect("agent start");
    assert!(matches!(batch.events(), [AdapterEvent::Turn { .. }]));
}
