use serde_json::{Value, json};

use sage_acp_core::NoResources as ForeignResources;
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory};
use sage_binding_acp::{StandardAcpEvent as AdapterEvent, StandardAcpTranslator, profile_for};

struct ToolCase<'a> {
    name: &'a str,
    raw_input: Value,
    category: ToolCategory,
    input_sub: Option<&'a str>,
    mcp_server: Option<&'a str>,
}

#[test]
fn antigravity_1_5_30_tools_classify_and_preserve_structured_inputs() {
    let profile = profile_for("antigravity").expect("antigravity profile");
    let cases = [
        ToolCase {
            name: "read_file",
            raw_input: json!({"Path": "/w/src/lib.rs"}),
            category: ToolCategory::Read,
            input_sub: None,
            mcp_server: None,
        },
        ToolCase {
            name: "edit_file",
            raw_input: json!({"Path": "/w/src/lib.rs"}),
            category: ToolCategory::Edit,
            input_sub: None,
            mcp_server: None,
        },
        ToolCase {
            name: "write_file",
            raw_input: json!({"Path": "/w/src/new.rs"}),
            category: ToolCategory::Edit,
            input_sub: None,
            mcp_server: None,
        },
        ToolCase {
            name: "run_command",
            raw_input: json!({"CommandLine": "cargo test"}),
            category: ToolCategory::Execute,
            input_sub: Some("cargo test"),
            mcp_server: None,
        },
        ToolCase {
            name: "search_web",
            raw_input: json!({"Query": "acp protocol 2026"}),
            category: ToolCategory::WebSearch,
            input_sub: Some("acp protocol 2026"),
            mcp_server: None,
        },
        ToolCase {
            name: "read_url_content",
            raw_input: json!({"Url": "https://example.com/spec"}),
            category: ToolCategory::Fetch,
            input_sub: Some("https://example.com/spec"),
            mcp_server: None,
        },
        ToolCase {
            name: "call_mcp_tool",
            raw_input: json!({"ServerName": "github", "ToolName": "list_prs", "Arguments": {"state": "open"}}),
            category: ToolCategory::Mcp,
            input_sub: Some("open"),
            mcp_server: Some("github"),
        },
        ToolCase {
            name: "ask_question",
            raw_input: json!({"questions": [{"question": "Ship now?"}]}),
            category: ToolCategory::Think,
            input_sub: Some("Ship now?"),
            mcp_server: None,
        },
        ToolCase {
            name: "define_subagent",
            raw_input: json!({"Name": "reviewer"}),
            category: ToolCategory::Subagent,
            input_sub: Some("reviewer"),
            mcp_server: None,
        },
        ToolCase {
            name: "manage_subagents",
            raw_input: json!({"Action": "list"}),
            category: ToolCategory::Subagent,
            input_sub: Some("list"),
            mcp_server: None,
        },
        ToolCase {
            name: "send_message",
            raw_input: json!({"message": "check logs"}),
            category: ToolCategory::Subagent,
            input_sub: Some("check logs"),
            mcp_server: None,
        },
        ToolCase {
            name: "swarm",
            raw_input: json!({"action": "status"}),
            category: ToolCategory::Subagent,
            input_sub: Some("status"),
            mcp_server: None,
        },
        ToolCase {
            name: "post_message",
            raw_input: json!({"text": "@verifier ready"}),
            category: ToolCategory::Subagent,
            input_sub: Some("@verifier ready"),
            mcp_server: None,
        },
        ToolCase {
            name: "read_board",
            raw_input: json!({"limit": 10}),
            category: ToolCategory::Subagent,
            input_sub: None,
            mcp_server: None,
        },
        ToolCase {
            name: "schedule",
            raw_input: json!({"CronExpression": "*/5 * * * *"}),
            category: ToolCategory::Execute,
            input_sub: Some("*/5 * * * *"),
            mcp_server: None,
        },
        ToolCase {
            name: "manage_task",
            raw_input: json!({"Action": "status"}),
            category: ToolCategory::Execute,
            input_sub: Some("status"),
            mcp_server: None,
        },
        ToolCase {
            name: "thought",
            raw_input: json!({"summary": "analyzing diff"}),
            category: ToolCategory::Think,
            input_sub: Some("analyzing diff"),
            mcp_server: None,
        },
        ToolCase {
            name: "plan",
            raw_input: json!({"plan": "three steps"}),
            category: ToolCategory::Think,
            input_sub: Some("three steps"),
            mcp_server: None,
        },
        ToolCase {
            name: "image",
            raw_input: json!({"Path": "/w/shot.png"}),
            category: ToolCategory::ImageView,
            input_sub: None,
            mcp_server: None,
        },
        ToolCase {
            name: "browser",
            raw_input: json!({"url": "https://localhost:3000"}),
            category: ToolCategory::Fetch,
            input_sub: Some("https://localhost:3000"),
            mcp_server: None,
        },
    ];

    for (idx, case) in cases.iter().enumerate() {
        let name = case.name;
        let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
        translator.begin_prompt("prompt-1").expect("prompt");
        let frame = json!({
            "method": "session/update",
            "params": {
                "sessionId": "session-1",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": format!("call-{idx}"),
                    "name": name,
                    "kind": "other",
                    "title": name,
                    "status": "in_progress",
                    "rawInput": case.raw_input,
                }
            }
        });
        let events = translator
            .translate_notification_value(frame, &ForeignResources)
            .expect("translate");
        let tool = events.iter().find_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        input_summary,
                        execution,
                        locations,
                        ..
                    },
                ..
            } => Some((category, input_summary, execution, locations)),
            _ => None,
        });
        let (cat, input_sum, exec, locs) = tool.unwrap_or_else(|| {
            panic!("expected ToolCall for {name}, got {events:?}");
        });
        assert_eq!(*cat, case.category, "tool={name}");
        if let Some(sub) = case.input_sub {
            assert!(
                input_sum.as_ref().is_some_and(|s| s.as_str().contains(sub)),
                "tool={name}: expected input_summary containing {sub:?}, got {input_sum:?}"
            );
        }
        if let Some(srv) = case.mcp_server {
            assert_eq!(
                exec.mcp_server.as_deref().map(|s| s.as_str()),
                Some(srv),
                "tool={name}"
            );
        }
        if matches!(name, "read_file" | "edit_file" | "write_file" | "image") {
            assert!(
                !locs.as_slice().is_empty(),
                "tool={name}: expected fallback location from rawInput.Path"
            );
        }
    }
}
