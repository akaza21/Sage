use serde_json::json;

use sage_acp_core::{ConfiguredResourceRoot, NativeResourceMapper, NoResources};
use sage_acp_protocol::{
    contract::{SafeText, SageRootId},
    intent::{NormalizedPayload, SafeResourceLocation, ToolCategory, UnavailableResourceReason},
    lifecycle::ItemLifecycle,
};
use sage_binding_acp::StandardAcpEvent;
use sage_test_support::temp_dir::TestTempDir;

use super::{antigravity_turn, ask, send};

struct Tool {
    category: ToolCategory,
    label: String,
    input: Option<String>,
    output: Option<String>,
    locations: Vec<SafeResourceLocation>,
}

fn tool(payloads: Vec<NormalizedPayload>) -> Tool {
    let text = |value: Option<&str>| value.map(str::to_owned);
    payloads
        .into_iter()
        .find_map(|payload| match payload {
            NormalizedPayload::ToolCall {
                category,
                label,
                input_summary,
                output_summary,
                locations,
                ..
            } => Some(Tool {
                category,
                label: label.as_str().to_owned(),
                input: text(input_summary.as_ref().map(SafeText::as_str)),
                output: text(output_summary.as_ref().map(SafeText::as_str)),
                locations: locations.as_slice().to_vec(),
            }),
            _ => None,
        })
        .expect("one tool call")
}

#[test]
fn antigravity_1_5_30_tools_classify_and_preserve_structured_inputs() {
    use ToolCategory::{
        Edit, Execute, Fetch, ImageView, Mcp, Other, Read, Subagent, Think, WebSearch,
    };
    for (name, raw_input, category, shown) in [
        ("read_file", json!({"Path": "/w/lib.rs"}), Read, None),
        ("edit_file", json!({"Path": "/w/lib.rs"}), Edit, None),
        ("write_file", json!({"Path": "/w/new.rs"}), Edit, None),
        ("image", json!({"Path": "/w/shot.png"}), ImageView, None),
        (
            "run_command",
            json!({"CommandLine": "ls"}),
            Execute,
            Some("ls"),
        ),
        (
            "search_web",
            json!({"Query": "acp"}),
            WebSearch,
            Some("acp"),
        ),
        (
            "read_url_content",
            json!({"Url": "https://a.test"}),
            Fetch,
            Some("https://a.test"),
        ),
        (
            "browser",
            json!({"url": "https://a.test"}),
            Fetch,
            Some("https://a.test"),
        ),
        (
            "call_mcp_tool",
            json!({"Arguments": {"state": "open"}}),
            Mcp,
            Some("open"),
        ),
        (
            "ask_question",
            json!({"questions": [{"question": "Go?"}]}),
            Think,
            Some("Go?"),
        ),
        (
            "plan",
            json!({"plan": "three steps"}),
            Think,
            Some("three steps"),
        ),
        (
            "define_subagent",
            json!({"Name": "critic"}),
            Subagent,
            Some("critic"),
        ),
        (
            "manage_subagents",
            json!({"Action": "list"}),
            Subagent,
            Some("list"),
        ),
        (
            "send_message",
            json!({"message": "hi"}),
            Subagent,
            Some("hi"),
        ),
        (
            "schedule",
            json!({"CronExpression": "* 5"}),
            Other,
            Some("* 5"),
        ),
        (
            "manage_task",
            json!({"Action": "status"}),
            Other,
            Some("status"),
        ),
    ] {
        let located = raw_input.get("Path").is_some();
        let shown_tool = tool(send(
            &mut antigravity_turn(),
            &NoResources,
            json!({"sessionUpdate": "tool_call", "toolCallId": "call-1", "name": name,
                "kind": "other", "title": name, "status": "in_progress", "rawInput": raw_input}),
        ));
        assert_eq!(shown_tool.category, category, "{name}");
        let input = shown_tool.input.unwrap_or_default();
        assert!(input.contains(shown.unwrap_or_default()), "{name}: {input}");
        assert_eq!(!shown_tool.locations.is_empty(), located, "{name}");
    }
}

#[test]
fn mcp_tools_classify_as_mcp_and_project_sanitized_inputs_and_outputs() {
    let mut translator = antigravity_turn();
    let started = tool(send(
        &mut translator,
        &NoResources,
        json!({"sessionUpdate": "tool_call", "toolCallId": "mcp-1", "kind": "execute",
            "title": "MCP Tool sage_create_artifact", "status": "pending",
            "rawInput": {"title": "Bob's System Diagram", "token": "sk-secret123456"}}),
    ));
    assert_eq!(started.category, ToolCategory::Mcp);
    assert_eq!(started.label, "sage_create_artifact");
    let input = started.input.expect("MCP input");
    assert!(input.contains("Bob's System Diagram"), "{input}");
    assert!(!input.contains("sk-secret123456"), "{input}");

    let asked = ask(
        &mut translator,
        json!({"toolCallId": "mcp-1", "kind": "execute", "title": "MCP Tool sage_create_artifact"}),
        json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]),
    );
    assert!(asked.iter().any(|payload| matches!(
        payload,
        NormalizedPayload::PermissionRequest {
            category: ToolCategory::Mcp,
            ..
        }
    )));

    let content = json!([{"type": "text", "text": "unknown field 'bogus'"}]);
    for (case, update) in [
        (
            "raw output",
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "mcp-1", "status": "failed",
                "rawOutput": {"content": content, "isError": true}}),
        ),
        (
            "content blocks",
            json!({"sessionUpdate": "tool_call", "toolCallId": "mcp-2", "status": "completed",
                "kind": "execute", "title": "MCP Tool sage_list_artifacts", "content": content}),
        ),
    ] {
        let done = tool(send(&mut translator, &NoResources, update));
        assert_eq!(done.category, ToolCategory::Mcp, "{case}");
        let output = done.output.expect("output");
        assert!(output.contains("unknown field 'bogus'"), "{case}: {output}");
    }
}

#[test]
fn read_file_falls_back_to_raw_input_locations_and_sanitized_input_summary() {
    let root = TestTempDir::new_canonical("sage-read-loc");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn hi() {}\n").unwrap();
    let mapper = NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::new(),
        canonical_native_root: root.path().canonicalize().unwrap(),
    }])
    .unwrap();
    let mut translator = antigravity_turn();
    let mut read = |id: &str, raw_input| {
        let shown = tool(send(
            &mut translator,
            &mapper,
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "kind": "read",
                "title": "Read file", "status": "completed", "locations": [],
                "rawInput": raw_input}),
        ));
        assert_eq!(shown.input, None, "{id}");
        shown
    };

    let existing = root
        .path()
        .canonicalize()
        .unwrap()
        .join("src")
        .join("lib.rs");
    let shown = read("existing", json!({"Path": existing}));
    assert_eq!(shown.label, "Read src/lib.rs");
    assert!(matches!(
        shown.locations.as_slice(),
        [SafeResourceLocation::Resource { resource }] if resource.relative_path.as_str() == "src/lib.rs"
    ));

    let missing = sage_core::win32_path::simplified(&root.join("src").join("missing.rs"));
    let shown = read("missing", json!({"file_path": missing}));
    assert_eq!(shown.label, "Read src/missing.rs");
    assert!(matches!(
        shown.locations.as_slice(),
        [SafeResourceLocation::Unavailable {
            reason: UnavailableResourceReason::Missing,
            display_resource: Some(resource),
            ..
        }] if resource.relative_path.as_str() == "src/missing.rs"
    ));

    let foreign = if cfg!(windows) {
        r"C:\Windows\win.ini"
    } else {
        "/etc/passwd"
    };
    let shown = read("foreign", json!({"Path": foreign}));
    assert!(matches!(
        shown.locations.as_slice(),
        [SafeResourceLocation::Unavailable {
            reason: UnavailableResourceReason::Foreign | UnavailableResourceReason::Missing,
            display_resource: None,
            ..
        }]
    ));
}

#[test]
fn a_tool_title_in_any_language_is_kept() {
    for title in ["cat été.txt", "git add été.txt"] {
        let shown = tool(send(
            &mut antigravity_turn(),
            &NoResources,
            json!({"sessionUpdate": "tool_call", "toolCallId": "any", "kind": "other",
                "title": title, "status": "in_progress"}),
        ));
        assert_eq!(shown.label, title);
    }
}

#[test]
fn an_antigravity_edit_that_did_not_succeed_is_stored_as_failed() {
    for (status, settled) in [
        ("completed", ItemLifecycle::Completed),
        ("failed", ItemLifecycle::Failed),
    ] {
        let mut translator = antigravity_turn();
        let edit = json!({"sessionUpdate": "tool_call", "toolCallId": "edit-1",
            "name": "edit_file", "kind": "edit", "title": "Edit", "status": "pending",
            "content": [{"type": "diff", "path": "/w/a.txt", "oldText": "a", "newText": "b"}]});
        send(&mut translator, &NoResources, edit);
        let events = translator
            .translate_notification_value(
                json!({"method": "session/update", "params": {"sessionId": "session-1",
                    "update": {"sessionUpdate": "tool_call_update", "toolCallId": "edit-1",
                        "status": status}}}),
                &NoResources,
            )
            .expect("settles");
        let edits: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                StandardAcpEvent::Item {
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

#[test]
fn zero_characters_are_left_out_of_shown_text_and_hide_no_secret() {
    let mut turn = antigravity_turn();
    let command = json!({"sessionUpdate": "tool_call", "toolCallId": "run", "title": "R\0un",
        "kind": "execute", "status": "completed", "rawInput": {"CommandLine": "ls"},
        "content": [{"type": "content", "content": {"type": "text",
            "text": "a\0b T\0O\0K\0E\0N\0=\0a\0b\0c\0d"}}]});
    let output = tool(send(&mut turn, &NoResources, command)).output;
    assert_eq!(output.as_deref(), Some("ab [redacted]"));

    let plan = json!({"sessionUpdate": "plan", "entries": [
        {"content": "ste\0p", "status": "pending", "priority": "low"}]});
    let NormalizedPayload::PlanEntries { entries } = &send(&mut turn, &NoResources, plan)[0] else {
        panic!("a plan");
    };
    assert_eq!(entries.as_slice()[0].label.as_str(), "step");

    let chunk = json!({"sessionUpdate": "agent_message_chunk", "_meta": {"complete": true},
        "content": {"type": "text", "text": "do\0ne"}});
    let NormalizedPayload::Text { text, .. } = &send(&mut turn, &NoResources, chunk)[0] else {
        panic!("an answer");
    };
    assert_eq!(text.as_str(), "done");
}
