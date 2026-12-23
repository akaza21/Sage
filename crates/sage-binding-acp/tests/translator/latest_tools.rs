use serde_json::{Value, json};

use sage_acp_core::NoResources as ForeignResources;
use sage_acp_protocol::{
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::ItemLifecycle,
};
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
            category: ToolCategory::Other,
            input_sub: Some("*/5 * * * *"),
            mcp_server: None,
        },
        ToolCase {
            name: "manage_task",
            raw_input: json!({"Action": "status"}),
            category: ToolCategory::Other,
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

#[test]
fn mcp_tools_classify_as_mcp_and_project_sanitized_inputs_and_outputs() {
    let profile = profile_for("antigravity").expect("antigravity profile");
    let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
    translator.begin_prompt("prompt-1").expect("prompt");

    // 1. agy sends MCP calls with kind="execute" and title="MCP Tool <name>".
    let start_events = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "mcp-1",
                        "kind": "execute",
                        "title": "MCP Tool sage_create_artifact",
                        "status": "pending",
                        "rawInput": {
                            "artifact_id": "arch-flow",
                            "title": "Bob's System Diagram",
                            "token": "sk-secret123456"
                        }
                    }
                }
            }),
            &ForeignResources,
        )
        .expect("translate tool_call");
    let (category, label, input_summary) = start_events
        .iter()
        .find_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        label,
                        input_summary,
                        ..
                    },
                ..
            } => Some((*category, label.as_str().to_owned(), input_summary.clone())),
            _ => None,
        })
        .expect("ToolCall event");
    assert_eq!(category, ToolCategory::Mcp);
    assert_eq!(label, "sage_create_artifact");
    let input = input_summary
        .expect("MCP input_summary")
        .as_str()
        .to_owned();
    assert!(input.contains("arch-flow"), "input={input}");
    assert!(input.contains("Bob's System Diagram"), "input={input}");
    assert!(!input.contains("sk-secret123456"), "secret leaked: {input}");

    // 2. Permission request carrying kind="execute" must not downgrade MCP back to Execute.
    let perm_events = translator
        .translate_permission_request_value(json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "session/request_permission",
            "params": {
                "sessionId": "session-1",
                "toolCall": {
                    "toolCallId": "mcp-1",
                    "kind": "execute",
                    "title": "MCP Tool sage_create_artifact"
                },
                "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }]
            }
        }))
        .expect("translate permission");
    assert!(perm_events.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::PermissionRequest {
                category: ToolCategory::Mcp,
                ..
            },
            ..
        }
    )));

    // 3. tool_call_update carrying MCP rawOutput with isError=true extracts outputSummary.
    let done_events = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "mcp-1",
                        "status": "failed",
                        "rawOutput": {
                            "content": [{ "type": "text", "text": "Invalid arguments: unknown field 'bogus'" }],
                            "isError": true
                        }
                    }
                }
            }),
            &ForeignResources,
        )
        .expect("translate tool_call_update");
    let output = done_events
        .iter()
        .find_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category: ToolCategory::Mcp,
                        output_summary,
                        ..
                    },
                ..
            } => output_summary.as_ref().map(|s| s.as_str().to_owned()),
            _ => None,
        })
        .expect("output_summary from rawOutput");
    assert!(
        output.contains("Invalid arguments: unknown field 'bogus'"),
        "{output}"
    );

    // 4. Direct MCP content blocks [{type:"text", text:...}] also populate outputSummary.
    let direct_events = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "mcp-2",
                        "kind": "execute",
                        "title": "MCP Tool sage_list_artifacts",
                        "status": "completed",
                        "content": [{ "type": "text", "text": "{\"artifacts\":[]}" }]
                    }
                }
            }),
            &ForeignResources,
        )
        .expect("translate direct content");
    assert!(direct_events.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall {
                category: ToolCategory::Mcp,
                output_summary: Some(out),
                ..
            },
            ..
        } if out.as_str().contains("\"artifacts\":[]")
    )));
}

#[test]
fn read_file_falls_back_to_raw_input_locations_and_sanitized_input_summary() {
    use sage_acp_core::{ConfiguredResourceRoot, NativeResourceMapper};
    use sage_acp_protocol::{
        contract::SageRootId,
        intent::{SafeResourceLocation, UnavailableResourceReason},
    };

    let root = std::env::temp_dir().join(format!(
        "sage-read-loc-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("src")).unwrap();
    let existing = root.join("src").join("lib.rs");
    std::fs::write(&existing, "pub fn hi() {}\n").unwrap();
    let canonical_root = root.canonicalize().unwrap();
    let existing_canon = existing.canonicalize().unwrap();
    let missing_path = root.join("src").join("missing.rs");
    let missing_display = missing_path.to_string_lossy().into_owned();
    let mapper = NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::new(),
        canonical_native_root: canonical_root.clone(),
    }])
    .unwrap();

    let profile = profile_for("antigravity").expect("antigravity profile");
    let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
    translator.begin_prompt("prompt-1").expect("prompt");

    // 1. Existing file with empty locations: [] falls back to rawInput.Path.
    let ev_existing = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "read-1",
                        "kind": "read",
                        "title": "Read file",
                        "status": "completed",
                        "locations": [],
                        "rawInput": { "Path": existing_canon.to_string_lossy() }
                    }
                }
            }),
            &mapper,
        )
        .expect("translate existing read");
    let (label, input, locs) = ev_existing
        .iter()
        .find_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        label,
                        input_summary,
                        locations,
                        ..
                    },
                ..
            } => Some((
                label.as_str().to_owned(),
                input_summary.clone(),
                locations.clone(),
            )),
            _ => None,
        })
        .unwrap();
    assert_eq!(label, "Read src/lib.rs");
    assert_eq!(input, None);
    assert!(matches!(
        locs.as_slice(),
        [SafeResourceLocation::Resource { resource }] if resource.relative_path.as_str() == "src/lib.rs"
    ));

    // 2. Missing workspace file preserves relative display path instead of blank "Read file".
    let ev_missing = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "read-2",
                        "kind": "read",
                        "title": "Read file",
                        "status": "failed",
                        "rawInput": { "file_path": missing_display }
                    }
                }
            }),
            &mapper,
        )
        .expect("translate missing read");
    assert!(ev_missing.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall {
                label,
                input_summary: None,
                locations,
                ..
            },
            ..
        } if label.as_str() == "Read src/missing.rs"
            && matches!(
                locations.as_slice(),
                [SafeResourceLocation::Unavailable {
                    reason: UnavailableResourceReason::Missing,
                    display_resource: Some(res),
                    ..
                }] if res.relative_path.as_str() == "src/missing.rs"
            )
    )));

    // 3. Foreign non-home path fails closed on input_summary.
    let foreign_path = if cfg!(windows) {
        r"C:\Windows\win.ini"
    } else {
        "/etc/passwd"
    };
    let ev_foreign = translator
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "session-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "read-3",
                        "kind": "read",
                        "title": "Read file",
                        "status": "completed",
                        "rawInput": { "Path": foreign_path }
                    }
                }
            }),
            &mapper,
        )
        .expect("translate foreign read");
    assert!(ev_foreign.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall {
                input_summary: None,
                locations,
                ..
            },
            ..
        } if matches!(
            locations.as_slice(),
            [SafeResourceLocation::Unavailable {
                reason: UnavailableResourceReason::Foreign | UnavailableResourceReason::Missing,
                display_resource: None,
                ..
            }]
        )
    )));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_antigravity_edit_that_did_not_succeed_is_stored_as_failed() {
    let profile = profile_for("antigravity").expect("antigravity profile");
    for (status, settled) in [
        ("completed", ItemLifecycle::Completed),
        ("failed", ItemLifecycle::Failed),
    ] {
        let mut translator = StandardAcpTranslator::new(profile, "session-1").expect("translator");
        translator.begin_prompt("prompt-1").expect("prompt");
        let mut send = |update: Value| {
            let frame = json!({"method":"session/update",
                "params":{"sessionId":"session-1","update":update}});
            translator
                .translate_notification_value(frame, &ForeignResources)
                .expect("translated")
        };
        send(
            json!({"sessionUpdate":"tool_call","toolCallId":"edit-1","name":"edit_file",
            "kind":"edit","title":"Edit","status":"pending","content":[
                {"type":"diff","path":"/w/a.txt","oldText":"a","newText":"b"}]}),
        );
        let events = send(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"edit-1",
            "status":status}),
        );
        let edits: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AdapterEvent::Item {
                    lifecycle,
                    payload: NormalizedPayload::FileChangeDiff { .. },
                    ..
                } => Some(*lifecycle),
                _ => None,
            })
            .collect();
        assert_eq!(edits, [settled], "{status}");
    }
}
