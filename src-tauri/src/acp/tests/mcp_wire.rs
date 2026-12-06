use crate::acp::core::mcp::{McpAdmission, McpServerDescriptor};
use serde_json::json;

#[test]
fn standard_acp_session_wire_keeps_empty_array_and_lists_admitted_servers() {
    let profile = crate::acp::bindings::standard_acp::profile_for("opencode").unwrap();
    let initialize = json!({
        "jsonrpc":"2.0","id":1,"result":{
            "protocolVersion":1,
            "agentCapabilities":{"mcpCapabilities":{"http":true}}
        }
    });
    let mut empty = crate::acp::bindings::standard_acp::StandardAcpHandshake::new(profile);
    empty.initialize().unwrap();
    empty.accept_initialize(&initialize).unwrap();
    let wire = serde_json::to_string(&empty.new_session("C:/repo").unwrap()).unwrap();
    assert!(wire.contains("\"mcpServers\":[]"), "{wire}");

    let admission = McpAdmission::for_test(vec![McpServerDescriptor::stdio_for_test(
        "files",
        "C:/tools/mcp.exe",
        &[],
        vec![],
    )])
    .unwrap();
    let mut injected =
        crate::acp::bindings::standard_acp::StandardAcpHandshake::with_mcp(profile, admission);
    injected.initialize().unwrap();
    injected.accept_initialize(&initialize).unwrap();
    let wire = injected.new_session("C:/repo").unwrap();
    assert_eq!(wire["params"]["mcpServers"].as_array().unwrap().len(), 1);
    assert_eq!(wire["params"]["mcpServers"][0]["name"], "files");
}
