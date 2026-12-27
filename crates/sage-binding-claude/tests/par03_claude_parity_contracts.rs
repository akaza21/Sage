use sage_acp_core::{
    AdapterEvent, EgressResolution, HarnessAdapter, ResourceMapper, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SageRootId,
    intent::{
        FileChangeOperation, NormalizedPayload, SafeResourceLocation, SafeResourceRef,
        ToolCategory, ToolDetail, ToolExecution, UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_binding_claude::sdk::test_support::{frame, ready};
use serde_json::{Value, json};

const CLAUDE_FIXTURE: &str = include_str!("fixtures/claude-stream-json-turn.jsonl");

struct RepoMapper;

impl ResourceMapper for RepoMapper {
    fn map_existing(&self, abs: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let resource = self
            .map_missing_display(abs)
            .ok_or(UnavailableResourceReason::Foreign)?;
        if resource.relative_path.as_str() == "hello.txt" {
            return Err(UnavailableResourceReason::Missing);
        }
        Ok(resource)
    }

    fn map_missing_display(&self, abs: &str) -> Option<SafeResourceRef> {
        let norm = abs.replace('\\', "/");
        let rel = norm
            .strip_prefix("D:/repo/")
            .or_else(|| norm.strip_prefix("/w/"))?;
        SafeResourceRef::new(SageRootId::parse("root-par03").expect("valid root"), rel).ok()
    }

    fn read_diff_context(&self, file: &SafeResourceRef) -> Option<String> {
        (file.relative_path.as_str() == "kept.rs").then(|| "old\nend\n".to_owned())
    }
}

fn replay_frames(frames: impl IntoIterator<Item = Value>) -> Vec<AdapterEvent> {
    let (mut runtime, _) = ready();
    let egress = runtime
        .command(prompt_command(
            "run parity",
            "turn-par03",
            SessionAccessMode::Ask,
        ))
        .expect("prompt command");
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .expect("prompt egress");
    frames
        .into_iter()
        .flat_map(|v| {
            runtime
                .ingest(&frame(v), &RepoMapper)
                .expect("ingest")
                .into_parts()
                .0
        })
        .collect()
}

fn tool_call<'a>(
    events: &'a [AdapterEvent],
    ext_id: &str,
    completed_only: bool,
) -> Option<(
    ToolCategory,
    &'a ToolExecution,
    Option<&'a str>,
    &'a [SafeResourceLocation],
)> {
    events.iter().rev().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state,
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    output_summary,
                    locations,
                    ..
                },
            ..
        } if id.external_id.as_str() == ext_id
            && (!completed_only || *tool_state == Some(ToolState::Completed)) =>
        {
            Some((
                *category,
                execution,
                output_summary.as_ref().map(|s| s.as_str()),
                locations.as_slice(),
            ))
        }
        _ => None,
    })
}

#[test]
fn a_captured_claude_turn_keeps_every_detail_of_its_tools() {
    let frames = CLAUDE_FIXTURE
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid fixture json"));
    let events = replay_frames(frames);

    let (ps_cat, ps_exec, _, _) = tool_call(&events, "toolu_ps_git", true).expect("ps");
    assert_eq!(
        (ps_cat, ps_exec.exit_code),
        (ToolCategory::Execute, Some(0))
    );

    let (w_cat, w_exec, _, _) = tool_call(&events, "toolu_write", true).expect("write");
    assert_eq!(w_cat, ToolCategory::Create);
    assert!(matches!(
        w_exec.detail.as_deref(),
        Some(ToolDetail::FileChange {
            operation: FileChangeOperation::Created,
            additions: Some(1),
            deletions: Some(0),
            ..
        })
    ));
    assert!(events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::FileChangeDiff { operation: FileChangeOperation::Created, .. },
            ..
        } if id.external_id.as_str() == "toolu_write:diff:0"
    )));

    let (_, ws_exec, _, _) = tool_call(&events, "toolu_websearch", true).expect("websearch");
    assert!(matches!(
        ws_exec.detail.as_deref(),
        Some(ToolDetail::WebSearch { query, sources })
            if query.as_str() == "mermaid flowchart syntax" && sources.as_slice().len() >= 5
    ));

    let (_, wf_exec, _, _) = tool_call(&events, "toolu_webfetch", true).expect("webfetch");
    assert!(matches!(
        wf_exec.detail.as_deref(),
        Some(ToolDetail::WebFetch { url, .. }) if url.as_str() == "https://example.com"
    ));

    let thought = events.iter().rev().find_map(|ev| match ev {
        AdapterEvent::Item {
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ThoughtSummary {
                    duration_ms,
                    estimated_tokens,
                    ..
                },
            ..
        } => Some((*duration_ms, *estimated_tokens)),
        _ => None,
    });
    assert_eq!(
        thought,
        Some((None, Some(204))),
        "Claude sends no thinking times, so none is made up"
    );

    assert_eq!(
        tool_call(&events, "toolu_toolsearch", false).map(|t| t.0),
        Some(ToolCategory::Search)
    );

    let (_, mcp_exec, _, _) = tool_call(&events, "toolu_mcp", false).expect("mcp");
    assert!(matches!(
        mcp_exec.detail.as_deref(),
        Some(ToolDetail::Mcp { server, tool, display_title, .. })
            if server.as_str() == "claude_ai_Claude_Docs"
                && tool.as_str() == "guide"
                && display_title.as_ref().map(|t| t.as_str()) == Some("Guide")
    ));
}

#[test]
fn a_change_is_stored_with_the_whole_file_before_and_after_it() {
    for (tool, input, original, changed) in [
        (
            "Edit",
            json!({"file_path":"/w/a.rs","old_string":"a","new_string":"b","replace_all":true}),
            "a\na\nend\n",
            "b\nb\nend\n",
        ),
        (
            "Edit",
            json!({"file_path":"/w/a.rs","old_string":"two","new_string":""}),
            "one\ntwo\nthree\n",
            "one\nthree\n",
        ),
        (
            "Write",
            json!({"file_path":"/w/a.rs","content":"new\n"}),
            "old\n",
            "new\n",
        ),
    ] {
        let replace_all = input["replace_all"].clone();
        let events = replay_frames([
            json!({"type":"assistant","message":{"id":"msg","role":"assistant","content":[
                {"type":"tool_use","id":"edit","name":tool,"input":input}]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"edit","content":"done"}]},
                "tool_use_result":{"filePath":"/w/a.rs","originalFile":original,
                    "replaceAll":replace_all == true}}),
        ]);
        let stored = events.iter().find_map(|event| match event {
            AdapterEvent::FilePair {
                old_text, new_text, ..
            } => Some((old_text.as_str(), new_text.as_str())),
            _ => None,
        });
        assert_eq!(stored, Some((original, changed)), "{tool}");
    }
}

#[test]
fn a_permission_card_says_what_happens_and_says_it_once() {
    let write = |path: &str| json!({"file_path":path,"content":"new\nend\n"});
    let edit = json!({"file_path":"/w/kept.rs","old_string":"old","new_string":"new"});
    let command = "cd web\nnpm test -- --watch=false";
    for (tool, input, description, expected) in [
        (
            "Write",
            write("/w/kept.rs"),
            "",
            "Overwrite kept.rs?\n-old\n+new\n end",
        ),
        (
            "Write",
            write("/w/hello.txt"),
            "",
            "Create hello.txt?\n+new\n+end",
        ),
        (
            "Write",
            write("/etc/x.txt"),
            "",
            "Write /etc/x.txt?\n+new\n+end",
        ),
        ("Edit", edit, "Edit kept.rs", "Edit kept.rs?\n-old\n+new"),
        (
            "Bash",
            json!({"command":command}),
            "cd web npm test -- --wa…",
            command,
        ),
    ] {
        let events = replay_frames([
            json!({"type":"assistant","session_id":"claude-session","message":{"id":"msg","role":"assistant",
                "content":[{"type":"tool_use","id":"t1","name":tool,"input":input}]}}),
            json!({"type":"control_request","request_id":"cli-1","request":{"subtype":"can_use_tool",
                "tool_name":tool,"tool_use_id":"t1","input":input,"description":description}}),
        ]);
        let asked = events.iter().find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                payload:
                    NormalizedPayload::PermissionRequest {
                        summary, reason, ..
                    },
                ..
            } => Some((
                summary.as_str(),
                reason.as_ref().map(|reason| reason.as_str()),
            )),
            _ => None,
        });
        assert_eq!(asked, Some((expected, None)));
    }
}

#[test]
fn plans_compaction_searches_and_background_commands_show_what_happened() {
    let events = replay_frames([
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
            {"type":"tool_use","id":"t-exit","name":"ExitPlanMode","input":{"plan":"# Migration Plan\n1. Schema\n2. UI"}},
            {"type":"tool_use","id":"t-plan","name":"Write","input":{"file_path":"C:\\Users\\user\\.claude\\plans\\draft.md","content":"# Draft"}},
            {"type":"tool_use","id":"t-tece","name":"text_editor_code_execution","input":{"path":"D:\\repo\\sample.py","command":"str_replace"}},
            {"type":"tool_use","id":"t-ws-text","name":"WebSearch","input":{"query":"rust gpui"}},
            {"type":"tool_use","id":"t-bg","name":"Bash","input":{"command":"sleep 5","run_in_background":true}}
        ]}}),
        json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"t-plan","content":"Plan file saved cleanly."},
            {"type":"tool_result","tool_use_id":"t-ws-text","content":"Links: [{\"title\":\"GPUI\",\"url\":\"https://gpui.rs\"}]"},
            {"type":"tool_result","tool_use_id":"t-bg","content":"Running in background"}
        ]},"tool_use_result":{"backgroundTaskId":"bg-1"}}),
        json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"pre_tokens":12000,"post_tokens":3000}}),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{}}),
    ]);

    let (_, exit_exec, _, _) = tool_call(&events, "t-exit", false).expect("exit plan");
    assert!(matches!(
        exit_exec.detail.as_deref(),
        Some(ToolDetail::SwitchMode { plan_markdown: Some(p), .. }) if p.as_str().contains("# Migration Plan")
    ));
    assert!(events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::Item {
            payload: NormalizedPayload::CompactionNotice,
            ..
        }
    )));
    let (plan_cat, _, plan_out, _) = tool_call(&events, "t-plan", true).expect("plan write");
    assert_eq!(
        (plan_cat, plan_out),
        (ToolCategory::Think, Some("Plan file saved cleanly."))
    );
    let (_, _, _, tece_locs) = tool_call(&events, "t-tece", false).expect("tece");
    assert!(tece_locs.iter().any(|l| matches!(
        l,
        SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py"
    )));
    let (_, ws_exec, _, _) = tool_call(&events, "t-ws-text", true).expect("ws fallback");
    assert!(matches!(
        ws_exec.detail.as_deref(),
        Some(ToolDetail::WebSearch { sources, .. }) if sources.as_slice().len() == 1
    ));
    let (_, bg_exec, _, _) = tool_call(&events, "t-bg", true).expect("bg bash");
    assert_eq!(
        bg_exec.exit_code, None,
        "a command still running has no exit code"
    );
}

#[test]
fn a_plan_waiting_for_approval_is_shown_whole_without_its_secrets() {
    let call = |plan: &str| {
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
            {"type":"tool_use","id":"t-exit-perm","name":"ExitPlanMode","input":{"plan":plan}}]}})
    };
    let perm_events = replay_frames([
        call("# Earlier plan"),
        json!({
            "type": "control_request",
            "request_id": "req-plan-1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "ExitPlanMode",
                "tool_use_id": "t-exit-perm",
                "input": {"plan": "# Plan\n- **Read the tail of D:\\repo\\AGENTS.md**\n- Token: Bearer sk-secret999"}
            }
        }),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{}}),
    ]);
    let (_, perm_exec, _, _) =
        tool_call(&perm_events, "t-exit-perm", false).expect("exit perm tool");
    assert!(matches!(
        perm_exec.detail.as_deref(),
        Some(ToolDetail::SwitchMode { plan_markdown: Some(md), .. })
            if md.as_str().contains("**Read the tail of D:\\repo\\AGENTS.md**")
                && !md.as_str().contains("sk-secret999")
    ));
    assert!(perm_events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest {
                category: ToolCategory::SwitchMode,
                summary,
                always_allow_scopes,
                is_plan_approval: true,
                ..
            },
            ..
        } if always_allow_scopes.as_slice().iter().any(|s| s.label.as_str() == "Start, auto-accept edits")
            && summary.as_str().contains("**Read the tail of D:\\repo\\AGENTS.md**")
            && !summary.as_str().contains("sk-secret999")
    )));
}

#[test]
fn a_subagents_report_that_repeats_its_last_words_shows_once() {
    for (report, shown) in [("Teal", 1), ("Teal, as in the logo", 2)] {
        let events = replay_frames([
            json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
                {"type":"tool_use","id":"one","name":"Agent","input":{"description":"Color","prompt":""}}]}}),
            json!({"type":"assistant","parent_tool_use_id":"one","uuid":"u1","message":{"id":"s1","content":[
                {"type":"text","text":"Teal\n"}]}}),
            json!({"type":"assistant","parent_tool_use_id":"one","uuid":"u2","message":{"id":"s2","content":[
                {"type":"tool_use","id":"back","name":"SubagentHandback","input":{"report":report}}]}}),
            json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
                {"type":"tool_result","tool_use_id":"one","content":report}]}}),
        ]);
        let answers = events.iter().filter(|event| {
            matches!(
                event,
                AdapterEvent::ChildLiveItem {
                    payload: NormalizedPayload::Text { .. },
                    ..
                }
            )
        });
        assert_eq!(answers.count(), shown, "{events:?}");
    }
}

#[test]
fn an_edit_outside_the_project_names_the_file_without_its_folders() {
    let events = replay_frames([
        json!({"type":"assistant","message":{"id":"msg","role":"assistant","content":[
            {"type":"tool_use","id":"edit","name":"Edit","input":{
                "file_path":"/home/someone/notes.md","old_string":"a","new_string":"b"}}]}}),
        json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"edit","content":"done"}]}}),
    ]);
    let shown = format!("{events:?}");
    assert!(shown.contains("notes.md"), "{shown}");
    assert!(!shown.contains("someone"), "{shown}");
}
