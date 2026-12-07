use crate::PiRuntime;
mod bridge;
mod fork;
mod titles;

pub use crate::runtime::fixtures::{SaturatedRefresh, pending_replies, saturated};
pub use bridge::*;
pub use fork::*;
use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, EgressResolution,
        HarnessAdapter, ResourceMapper,
    },
    prompt::Prompt,
    transport::{Frame, IncrementalFrameDecoder},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId, SageServerRequestId},
    intent::SafeResourceRef,
    permissions::PermissionDecision,
};
use serde_json::{Value, json};
pub use titles::*;

pub struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(
        &self,
        path: &str,
    ) -> Result<
        sage_acp_protocol::intent::SafeResourceRef,
        sage_acp_protocol::intent::UnavailableResourceReason,
    > {
        if path == r"C:\repo\src\lib.rs" {
            return SafeResourceRef::new(SageRootId::parse("root-pi").unwrap(), "src/lib.rs")
                .map_err(|_| sage_acp_protocol::intent::UnavailableResourceReason::Unsupported);
        }
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
    }
}

pub fn fixture_runtime(epoch: u64) -> PiRuntime {
    PiRuntime::fixture(
        RuntimeEpoch::new(epoch).expect("epoch"),
        SageAgentSessionId::parse(format!("session-pi-{epoch}")).expect("session"),
    )
}

pub struct QuestionClock(std::sync::Arc<std::sync::Mutex<std::time::Instant>>);

impl QuestionClock {
    pub fn new(runtime: &mut PiRuntime) -> Self {
        let clock = std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
        runtime.translator.question_clock = Some(std::sync::Arc::clone(&clock));
        Self(clock)
    }

    pub fn now(&self) -> std::time::Instant {
        *self.0.lock().unwrap()
    }

    pub fn advance_ms(&self, millis: u64) {
        *self.0.lock().unwrap() += std::time::Duration::from_millis(millis);
    }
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
    assert_eq!(batch.egress().len(), 1);
    let models = request(&batch.egress()[0]);
    let token = batch.egress()[0].token().clone();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("models queued");
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .expect("models written");
    let batch = runtime
        .ingest(
            &response(
                &models,
                json!({"models":[{"provider":"openai","id":"gpt","name":"GPT","contextWindow":200000}]}),
            ),
            &Mapper,
        )
        .expect("models response");
    assert!(matches!(
        batch.events(),
        [
            AdapterEvent::Initialized { .. },
            AdapterEvent::Models { .. }
        ]
    ));
    let AdapterEvent::Initialized { capabilities } = &batch.events()[0] else {
        panic!("initialized")
    };
    assert_eq!(capabilities.model_count, 1);
    assert_eq!(runtime.capabilities().as_ref(), Some(capabilities));
    let AdapterEvent::Models { models, .. } = &batch.events()[1] else {
        panic!("models")
    };
    assert_eq!(models.iter().filter(|model| model.is_default).count(), 1);
}

pub fn ready(runtime: &mut PiRuntime) {
    let levels = ready_until_levels(runtime);
    answer_levels(runtime, levels);
}

pub(crate) fn answer_levels(runtime: &mut PiRuntime, levels: Value) {
    let batch = runtime
        .ingest(
            &response(&levels, json!({"levels":["off","high"]})),
            &Mapper,
        )
        .expect("levels response");
    assert!(matches!(batch.events(), [AdapterEvent::IgnoredDuplicate]));
    assert!(batch.egress().is_empty());
}

pub fn ready_until_levels(runtime: &mut PiRuntime) -> Value {
    initialize(runtime);
    open_until_levels(runtime)
}

pub(crate) fn open_until_levels(runtime: &mut PiRuntime) -> Value {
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
        .expect("post-activation thinking discovery");
    let levels = deliver(runtime, levels);
    assert_eq!(levels["type"], "get_available_thinking_levels");
    levels
}

pub fn running(runtime: &mut PiRuntime) {
    let prompt = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "Inspect read-only").expect("prompt"),
            client_message_id: RequiredText::new("client", "client-pi-1").expect("client"),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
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

pub fn external_session(runtime: &PiRuntime) -> Option<sage_acp_protocol::intent::ExternalId> {
    runtime.external_session.clone()
}
