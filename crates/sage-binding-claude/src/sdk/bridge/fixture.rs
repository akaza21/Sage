use serde_json::{Value, json};

use super::*;

pub(super) const SESSION: &str = "0b7d6c8e-3c1a-4f7e-9a51-2f6d8c1e4b90";

pub(in crate::sdk) fn initialized() -> SdkBridge {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    assert_eq!(sdk["request"]["subtype"], "initialize");
    let reply = json!({
        "commands": [{"name":"compact","description":"Compact the chat","argumentHint":"[focus]"}],
        "current_permission_mode": "default",
        "models": [{"value":"sonnet","displayName":"Sonnet","supportsEffort":true,"supportedEffortLevels":["low","high"]}],
    });
    let init = bridge.inbound(&success(&sdk, reply)).unwrap();
    let [BridgeEvent::Initialized { settings, commands }] = &init.events[..] else {
        panic!("expected Initialized: {:?}", init.events);
    };
    assert_eq!(settings.mode, "default");
    assert_eq!(commands[0].name, "compact");

    let sdk = bridge.outbound(BridgeCommand::StartSession).unwrap();
    assert_eq!(sdk["request"]["subtype"], "get_settings");
    let ready = bridge
        .inbound(&success(&sdk, json!({"applied":{}})))
        .unwrap();
    let [BridgeEvent::SessionReady { commands }] = &ready.events[..] else {
        panic!("expected SessionReady: {:?}", ready.events);
    };
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "compact");
    assert_eq!(commands[0].description, "Compact the chat");
    assert_eq!(commands[0].input_hint.as_deref(), Some("[focus]"));
    bridge
}

pub(super) fn success(request: &Value, response: Value) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":request["request_id"],"response":response}})
}
