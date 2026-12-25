//! Black-box contract tests for PAR-03 Claude Code binding parity.
//!
//! Contracts locked in:
//! 1. Scrubbed captured Claude turn normalizes PowerShell `exit_code == Some(0)`, `Write` -> `Create`
//!    and `FileChangeDiff`, `WebSearch` `sources >= 5`, `WebFetch` `url`, `Agent` -> `Collaboration`
//!    with child `Read`, non-dropped `ThoughtSummary` (`estimated_tokens` and `duration_ms`),
//!    `ToolSearch` -> `Search`, and MCP `display_title`.
//! 2. `ExitPlanMode` `plan_markdown`, `system:compact_boundary` -> `CompactionNotice`,
//!    `text_editor_code_execution` `locations`, `.claude/plans/*` preserving `ToolCategory::Think`,
//!    and `WebSearch` `Links: [...]` fallback.

use sage_acp_core::{
    AdapterEvent, EgressResolution, HarnessAdapter, ResourceMapper, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{SageRootId, SageTurnId},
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
        let norm = abs.replace('\\', "/");
        let rel = norm
            .strip_prefix("D:/repo/")
            .or_else(|| norm.strip_prefix("/w/"))
            .ok_or(UnavailableResourceReason::Foreign)?;
        if rel == "hello.txt" {
            return Err(UnavailableResourceReason::Missing);
        }
        SafeResourceRef::new(SageRootId::parse("root-par03").expect("valid root"), rel)
            .map_err(|_| UnavailableResourceReason::Unsupported)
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
fn par03_captured_claude_turn_parity_contracts() {
    let frames = CLAUDE_FIXTURE
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid fixture json"));
    let events = replay_frames(frames);

    // 1. PowerShell exit_code == Some(0) on success.
    let (ps_cat, ps_exec, _, _) = tool_call(&events, "toolu_ps_git", true).expect("ps");
    assert_eq!(
        (ps_cat, ps_exec.exit_code),
        (ToolCategory::Execute, Some(0))
    );

    // 2. Write -> Create + ToolDetail::FileChange(Created) + linked FileChangeDiff.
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

    // 3. WebSearch sources >= 5.
    let (_, ws_exec, _, _) = tool_call(&events, "toolu_websearch", true).expect("websearch");
    assert!(matches!(
        ws_exec.detail.as_deref(),
        Some(ToolDetail::WebSearch { query, sources })
            if query.as_str() == "mermaid flowchart syntax" && sources.as_slice().len() >= 5
    ));

    // 4. WebFetch typed url.
    let (_, wf_exec, _, _) = tool_call(&events, "toolu_webfetch", true).expect("webfetch");
    assert!(matches!(
        wf_exec.detail.as_deref(),
        Some(ToolDetail::WebFetch { url, .. }) if url.as_str() == "https://example.com"
    ));

    // 5. Agent -> Collaboration + child Read.
    assert!(events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::ChildThreadItem {
            child_thread_id,
            payload: NormalizedPayload::Collaboration { .. },
            ..
        } if child_thread_id.as_str() == "toolu_agent"
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        AdapterEvent::ChildLiveItem {
            child_thread_id,
            payload: NormalizedPayload::ToolCall { category: ToolCategory::Read, .. },
            ..
        } if child_thread_id.as_str() == "toolu_agent"
    )));

    // 6. Encrypted thinking -> non-dropped ThoughtSummary with estimated_tokens=204 and no fake
    //    receipt-time duration_ms (Claude stream-json carries no harness thinking timestamps, W5-Z5).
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
        "Z5: completed Claude encrypted thinking must carry estimated_tokens=204 and omit fabricated receipt-time duration_ms"
    );

    // 7. ToolSearch -> Search (H5).
    assert_eq!(
        tool_call(&events, "toolu_toolsearch", false).map(|t| t.0),
        Some(ToolCategory::Search)
    );

    // 8. MCP display_title from tool_use_meta.
    let (_, mcp_exec, _, _) = tool_call(&events, "toolu_mcp", false).expect("mcp");
    assert!(matches!(
        mcp_exec.detail.as_deref(),
        Some(ToolDetail::Mcp { server, tool, display_title, .. })
            if server.as_str() == "claude_ai_Claude_Docs"
                && tool.as_str() == "guide"
                && display_title.as_ref().map(|t| t.as_str()) == Some("Guide")
    ));
}

fn stored_texts(tool: Value, result: Value) -> (String, String) {
    replay_frames([
        json!({"type":"assistant","session_id":"claude-session","message":{"id":"msg","role":"assistant","content":[tool]}}),
        json!({"type":"user","session_id":"claude-session","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"edit","content":"done"}
        ]},"tool_use_result":result}),
    ])
    .into_iter()
    .find_map(|event| match event {
        AdapterEvent::FilePair {
            old_text, new_text, ..
        } => Some((old_text, new_text)),
        _ => None,
    })
    .expect("stored change")
}

#[test]
fn a_change_is_stored_with_the_whole_file_before_and_after_it() {
    let whole = |old: &str, new: &str| (old.to_owned(), new.to_owned());
    assert_eq!(
        stored_texts(
            json!({"type":"tool_use","id":"edit","name":"Edit","input":{"file_path":"/w/a.rs","old_string":"a","new_string":"b","replace_all":true}}),
            json!({"filePath":"/w/a.rs","originalFile":"a\na\nend\n","replaceAll":true}),
        ),
        whole("a\na\nend\n", "b\nb\nend\n")
    );
    assert_eq!(
        stored_texts(
            json!({"type":"tool_use","id":"edit","name":"Edit","input":{"file_path":"/w/a.rs","old_string":"two","new_string":""}}),
            json!({"filePath":"/w/a.rs","originalFile":"one\ntwo\nthree\n"}),
        ),
        whole("one\ntwo\nthree\n", "one\nthree\n")
    );
    assert_eq!(
        stored_texts(
            json!({"type":"tool_use","id":"edit","name":"Write","input":{"file_path":"/w/a.rs","content":"new\n"}}),
            json!({"type":"update","filePath":"/w/a.rs","content":"new\n","originalFile":"old\n"}),
        ),
        whole("old\n", "new\n")
    );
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
fn par03_plan_exit_compaction_internal_plan_and_text_editor_contracts() {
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
        "P3-3: background Bash must not get synthetic exit_code=Some(0)"
    );

    // L-S5: ExitPlanMode arriving via can_use_tool persists ToolDetail::SwitchMode.plan_markdown
    // and offers Claude-style plan approval scope labels.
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
fn a_restore_answered_without_a_file_list_does_not_count_as_zero_files() {
    use sage_acp_protocol::session_control::{ConversationTarget, SessionControl};
    use sage_binding_claude::sdk::test_support::{Bridge, success};
    const MESSAGE: &str = "6f9619ff-8b86-4011-b42d-00cf4fc964ff";
    let prompt = sage_acp_core::Prompt::new("prompt", "hi").unwrap();
    let mut bridge = Bridge::prompted(&prompt, MESSAGE);
    let control = SessionControl::RewindFiles {
        target: ConversationTarget {
            turn_id: SageTurnId::parse(format!("turn-{MESSAGE}")).unwrap(),
            native_turn_id: None,
            inclusive_native_turn_id: None,
            following_messages: 0,
            prompt_digest: None,
        },
        dry_run: false,
    };
    let restore = bridge.session_control(&control);
    assert_eq!(
        bridge.native(&success(&restore, json!({"canRewind": true}))),
        sage_acp_core::NativeRpcReply::Controlled(None)
    );
    let restore = bridge.session_control(&control);
    assert_eq!(
        bridge.native(&success(&restore, json!({}))),
        sage_acp_core::NativeRpcReply::Rejected
    );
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
