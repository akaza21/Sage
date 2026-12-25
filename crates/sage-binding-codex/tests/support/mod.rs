use sage_acp_core::{NoResources, Prompt};
use sage_acp_protocol::contract::{RequiredText, RuntimeEpoch, SageAgentSessionId};
use sage_binding_codex::{
    CodexAdapter,
    test_identity::{MANAGED_CODEX_HOME, user_agent},
};
use serde_json::{Value, json};

pub(super) fn turn_frame(method: &str, extra: &Value) -> Value {
    let mut frame = json!({"method":method,"params":{
        "threadId":"thread-par04","turnId":"turn-par04"
    }});
    let params = frame["params"].as_object_mut().unwrap();
    params.extend(extra.as_object().unwrap().clone());
    frame
}

pub(super) fn live_adapter() -> CodexAdapter {
    let mut adapter = CodexAdapter::for_test(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("par04-session").unwrap(),
    );
    let answer = |adapter: &mut CodexAdapter, frame: Value| {
        adapter
            .ingest(&serde_json::to_vec(&frame).unwrap(), &NoResources)
            .unwrap();
    };
    adapter.initialize(1).unwrap();
    answer(
        &mut adapter,
        json!({"id":1,"result":{
            "userAgent":user_agent("sage", "unknown"),"codexHome":MANAGED_CODEX_HOME,
            "platformFamily":"windows","platformOs":"windows"
        }}),
    );
    let root = adapter.project_root(r"D:\repo".into()).unwrap();
    adapter.start(2, &root, None).unwrap();
    answer(
        &mut adapter,
        json!({"id":2,"result":{"thread":{"id":"thread-par04"}}}),
    );
    let prompt = Prompt::new("prompt", "run parity").unwrap();
    let client = RequiredText::new("client", "client-par04").unwrap();
    adapter.prompt(3, &prompt, &client).unwrap();
    answer(
        &mut adapter,
        turn_frame(
            "turn/started",
            &json!({"turn":{"id":"turn-par04","status":"inProgress"}}),
        ),
    );
    adapter
}
