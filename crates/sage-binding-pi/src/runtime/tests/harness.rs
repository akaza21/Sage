use super::*;
use sage_acp_core::adapter::AdapterBatch;
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    lifecycle::ItemLifecycle,
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigValue},
};

pub(super) fn active(epoch: u64) -> PiRuntime {
    let mut runtime = fixture_runtime(epoch);
    ready(&mut runtime);
    running(&mut runtime);
    runtime
}

pub(super) fn feed(runtime: &mut PiRuntime, value: Value, context: &str) -> AdapterBatch {
    runtime.ingest(&frame(value), &Mapper).expect(context)
}

pub(super) fn respond(
    runtime: &mut PiRuntime,
    request: &Value,
    data: Value,
    context: &str,
) -> AdapterBatch {
    runtime
        .ingest(&response(request, data), &Mapper)
        .expect(context)
}

pub(super) fn deliver_only(runtime: &mut PiRuntime, batch: &AdapterBatch) -> Value {
    assert_eq!(batch.egress().len(), 1);
    let value = request(&batch.egress()[0]);
    let token = batch.egress()[0].token().clone();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .unwrap();
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .unwrap();
    value
}

pub(super) fn sole_item(batch: &AdapterBatch) -> (&NormalizedPayload, &ItemLifecycle) {
    let [
        AdapterEvent::Item {
            payload, lifecycle, ..
        },
    ] = batch.events()
    else {
        panic!("expected one item: {:?}", batch.events())
    };
    (payload, lifecycle)
}

pub(super) fn count_events(batch: &AdapterBatch, wanted: impl Fn(&AdapterEvent) -> bool) -> usize {
    batch.events().iter().filter(|event| wanted(event)).count()
}

pub(super) fn any_event(batch: &AdapterBatch, wanted: impl Fn(&AdapterEvent) -> bool) -> bool {
    count_events(batch, wanted) > 0
}

pub(super) fn config_wire(runtime: &PiRuntime) -> Value {
    serde_json::to_value(runtime.session_config().expect("Pi config")).expect("config json")
}

pub(super) fn select_intent(epoch: u64, config_id: &str, value: &str) -> ConfigIntent {
    ConfigIntent {
        owner: RuntimeOwner {
            project_id: SageProjectId::parse("project-pi").unwrap(),
            chat_id: SageChatId::parse("chat-pi").unwrap(),
            session_id: SageAgentSessionId::parse(format!("session-pi-{epoch}")).unwrap(),
            runtime_epoch: RuntimeEpoch::new(epoch).unwrap(),
        },
        expected_config_revision: serde_json::from_value(json!("1")).unwrap(),
        mutation: ConfigMutation::Option {
            config_id: ConfigId::new("configId", config_id).unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("value", value).unwrap(),
            },
        },
    }
}

pub(super) fn resolve_permission(id: &str, decision: PermissionDecision) -> AdapterCommand {
    AdapterCommand::ResolvePermission {
        request_id: SageServerRequestId::parse(id).expect("request"),
        decision,
    }
}

pub(super) fn assistant(event: Value) -> Value {
    json!({"type":"message_update","assistantMessageEvent":event})
}

pub(super) fn text_delta(delta: &str) -> Value {
    assistant(json!({"type":"text_delta","delta":delta}))
}

pub(super) fn text_content(text: &str) -> Value {
    json!([{"type":"text","text":text}])
}

pub(super) fn read_start(id: &str, with_path: bool) -> Value {
    let mut start = json!({"type":"tool_execution_start","toolCallId":id,"toolName":"read"});
    if with_path {
        start["args"] = json!({"path":r"C:\repo\src\lib.rs"});
    }
    start
}

pub(super) fn tool_update(id: &str, content: Value) -> Value {
    json!({"type":"tool_execution_update","toolCallId":id,"partialResult":{"content":content}})
}

pub(super) fn tool_end(id: &str, content: Value) -> Value {
    json!({"type":"tool_execution_end","toolCallId":id,"result":{"content":content},"isError":false})
}
