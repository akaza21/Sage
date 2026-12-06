use serde_json::{Value, json};

use crate::acp::bindings::standard_acp::wire::decode_frame;

#[test]
fn command_catalog_raw_ceiling_decodes_only_admitted_arrays() {
    for count in [600, 2048, 2049] {
        let commands: Vec<_> = (0..count)
            .map(|i| json!({"name":format!("cmd{i}"),"description":"Command"}))
            .collect();
        let acp = json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"session","update":{"sessionUpdate":"available_commands_update",
            "availableCommands":commands}}});
        let rpc = json!({"type":"response","command":"get_commands","success":true,
            "id":"commands","data":{"commands":commands}});
        for value in [acp, rpc] {
            let decoded = decode_frame(value.to_string().as_bytes());
            assert_eq!(decoded.is_ok(), count <= 2048);
        }
    }
    let oversized = Value::Array(vec![Value::Null; 513]);
    for value in [
        json!({"type":"response","command":"get_state","success":true,"data":{"commands":oversized}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"agent_message_chunk","availableCommands":oversized}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"update":{
            "sessionUpdate":"available_commands_update","availableCommands":[{"aliases":oversized}]}}}),
        json!({"type":"response","command":"get_commands","success":true,"data":{
            "commands":[{"aliases":oversized}]}}),
    ] {
        assert!(decode_frame(value.to_string().as_bytes()).is_err());
    }
}
