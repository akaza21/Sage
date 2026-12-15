//! Black-box contract tests for PAR-03 Claude Code binding parity.
//!
//! Contracts locked in:
//! 1. Replaying the scrubbed captured Claude stream-json turn normalizes PowerShell `exit_code == Some(0)`,
//!    `Write` -> `Create` + `FileChangeDiff`, `WebSearch` `sources >= 5`, `WebFetch` `url`,
//!    `Agent` -> `Collaboration` with a child `Read`, non-dropped `ThoughtSummary` from `thinking_tokens`,
//!    `ToolSearch` -> `Other`, and MCP `display_title`.
//! 2. `ExitPlanMode` carries `plan_markdown` in `ToolDetail::SwitchMode`, `system:compact_boundary`
//!    emits `CompactionNotice`, `text_editor_code_execution` populates `locations`, and `.claude/plans/*`
//!    writes keep `ToolCategory::Think` across `tool_result` without being re-classified as `Edit`.

use sage_acp_core::{
    AdapterEvent, EgressResolution, HarnessAdapter, ResourceMapper, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SageRootId,
    intent::{
        FileChangeOperation, NormalizedPayload, SafeResourceLocation, SafeResourceRef,
        ToolCategory, ToolDetail, UnavailableResourceReason,
    },
    lifecycle::ToolState,
};
use sage_binding_claude::sdk::test_support::{frame, ready};
use serde_json::{Value, json};

const CLAUDE_FIXTURE: &str = include_str!("fixtures/claude-stream-json-turn.jsonl");

struct RepoMapper;

impl ResourceMapper for RepoMapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let norm = absolute_path.replace('\\', "/");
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

    fn map_missing_display(&self, absolute_path: &str) -> Option<SafeResourceRef> {
        let norm = absolute_path.replace('\\', "/");
        let rel = norm
            .strip_prefix("D:/repo/")
            .or_else(|| norm.strip_prefix("/w/"))?;
        SafeResourceRef::new(SageRootId::parse("root-par03").expect("valid root"), rel).ok()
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
    let mut events = Vec::new();
    for value in frames {
        let (batch_events, _) = runtime
            .ingest(&frame(value), &RepoMapper)
            .expect("ingest frame")
            .into_parts();
        events.extend(batch_events);
    }
    events
}

#[test]
fn par03_captured_claude_turn_parity_contracts() {
    let frames: Vec<Value> = CLAUDE_FIXTURE
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("valid fixture json"))
        .collect();
    let events = replay_frames(frames);

    // 1. PowerShell exit_code == Some(0) on success.
    let ps_done = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str() == "toolu_ps_git" => Some((*category, execution.exit_code)),
        _ => None,
    });
    assert_eq!(ps_done, Some((ToolCategory::Execute, Some(0))));

    // 2. Write -> Create, with ToolDetail::FileChange(Created) and a linked FileChangeDiff.
    let write_done = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str() == "toolu_write" => {
            Some((*category, execution.detail.clone()))
        }
        _ => None,
    });
    let Some((write_cat, Some(write_detail))) = write_done else {
        panic!("expected completed Write tool with FileChange detail");
    };
    assert_eq!(write_cat, ToolCategory::Create);
    assert!(matches!(
        write_detail.as_ref(),
        ToolDetail::FileChange {
            operation: FileChangeOperation::Created,
            additions: Some(1),
            deletions: Some(0),
            ..
        }
    ));
    let has_create_diff = events.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::Item {
                id,
                payload: NormalizedPayload::FileChangeDiff {
                    operation: FileChangeOperation::Created,
                    ..
                },
                ..
            } if id.external_id.as_str() == "toolu_write:diff:0"
        )
    });
    assert!(
        has_create_diff,
        "Write must emit linked FileChangeDiff(Created)"
    );

    // 3. WebSearch sources >= 5.
    let search_sources = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str() == "toolu_websearch" => match execution.detail.as_deref() {
            Some(ToolDetail::WebSearch { query, sources }) => {
                Some((query.as_str().to_owned(), sources.as_slice().len()))
            }
            _ => None,
        },
        _ => None,
    });
    let (query, count) = search_sources.expect("completed WebSearch with detail");
    assert_eq!(query, "mermaid flowchart syntax");
    assert!(count >= 5, "expected >= 5 web sources, got {count}");

    // 4. WebFetch carries typed url in ToolDetail::WebFetch.
    let fetch_url = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str() == "toolu_webfetch" => match execution.detail.as_deref() {
            Some(ToolDetail::WebFetch { url, .. }) => Some(url.as_str().to_owned()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(fetch_url.as_deref(), Some("https://example.com"));

    // 5. Agent -> Collaboration with a child Read.
    let has_collab = events.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::ChildThreadItem {
                payload: NormalizedPayload::Collaboration { .. },
                child_thread_id,
                ..
            } if child_thread_id.as_str() == "toolu_agent"
        )
    });
    assert!(has_collab, "Agent must emit Collaboration ChildThreadItem");
    let has_child_read = events.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::ChildLiveItem {
                child_thread_id,
                payload: NormalizedPayload::ToolCall {
                    category: ToolCategory::Read,
                    ..
                },
                ..
            } if child_thread_id.as_str() == "toolu_agent"
        )
    });
    assert!(has_child_read, "Agent subagent must emit child Read tool");

    // 6. thinking_tokens -> non-dropped ThoughtSummary with estimated_tokens.
    let thought_tokens = events
        .iter()
        .filter_map(|ev| match ev {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ThoughtSummary {
                        estimated_tokens, ..
                    },
                ..
            } => *estimated_tokens,
            _ => None,
        })
        .max();
    assert_eq!(thought_tokens, Some(204));

    // 7. ToolSearch -> Other.
    let tool_search_cat = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::ToolCall { category, .. },
            ..
        } if id.external_id.as_str() == "toolu_toolsearch" => Some(*category),
        _ => None,
    });
    assert_eq!(tool_search_cat, Some(ToolCategory::Other));

    // 8. MCP call populates ToolDetail::Mcp with display_title from tool_use_meta.
    let mcp_detail = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str() == "toolu_mcp" => execution.detail.clone(),
        _ => None,
    });
    assert!(matches!(
        mcp_detail.as_deref(),
        Some(ToolDetail::Mcp { server, tool, display_title, .. })
            if server.as_str() == "claude_ai_Claude_Docs"
                && tool.as_str() == "guide"
                && display_title.as_ref().map(|t| t.as_str()) == Some("Guide")
    ));
}

#[test]
fn par03_plan_exit_compaction_internal_plan_and_text_editor_contracts() {
    let events = replay_frames([
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[
            {"type":"tool_use","id":"t-exit","name":"ExitPlanMode","input":{"plan":"# Migration Plan\n1. Schema\n2. UI"}},
            {"type":"tool_use","id":"t-plan","name":"Write","input":{"file_path":"C:\\Users\\user\\.claude\\plans\\draft.md","content":"# Draft"}},
            {"type":"tool_use","id":"t-tece","name":"text_editor_code_execution","input":{"path":"D:\\repo\\sample.py","command":"str_replace"}},
            {"type":"tool_use","id":"t-ws-text","name":"WebSearch","input":{"query":"rust gpui"}}
        ]}}),
        json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"t-plan","content":"Plan file saved cleanly."},
            {"type":"tool_result","tool_use_id":"t-ws-text","content":"Links: [{\"title\":\"GPUI\",\"url\":\"https://gpui.rs\"}]"}
        ]}}),
        json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"pre_tokens":12000,"post_tokens":3000}}),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{}}),
    ]);

    // ExitPlanMode -> ToolDetail::SwitchMode.plan_markdown
    let plan_md = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str() == "t-exit" => match execution.detail.as_deref() {
            Some(ToolDetail::SwitchMode { plan_markdown, .. }) => {
                plan_markdown.as_ref().map(|p| p.as_str().to_owned())
            }
            _ => None,
        },
        _ => None,
    });
    assert!(
        plan_md
            .as_deref()
            .is_some_and(|p| p.contains("# Migration Plan")),
        "ExitPlanMode must populate ToolDetail::SwitchMode.plan_markdown: {plan_md:?}"
    );

    // compact_boundary -> CompactionNotice
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            AdapterEvent::Item {
                payload: NormalizedPayload::CompactionNotice,
                ..
            }
        )),
        "system:compact_boundary must emit NormalizedPayload::CompactionNotice"
    );

    // .claude/plans/* Write keeps ToolCategory::Think across tool_result (output_summary not suppressed as Edit)
    let plan_done = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    output_summary,
                    ..
                },
            ..
        } if id.external_id.as_str() == "t-plan" => Some((
            *category,
            output_summary.as_ref().map(|s| s.as_str().to_owned()),
        )),
        _ => None,
    });
    assert_eq!(
        plan_done,
        Some((ToolCategory::Think, Some("Plan file saved cleanly.".into())))
    );

    // text_editor_code_execution populates locations from input.path
    let tece_has_loc = events.iter().any(|ev| {
        matches!(
            ev,
            AdapterEvent::Item {
                id,
                payload: NormalizedPayload::ToolCall { locations, .. },
                ..
            } if id.external_id.as_str() == "t-tece"
                && locations.as_slice().iter().any(|loc| matches!(
                    loc,
                    SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py"
                ))
        )
    });
    assert!(
        tece_has_loc,
        "text_editor_code_execution must populate locations"
    );

    // WebSearch Links: [...] text fallback parses WebSource when tool_use_result.results is absent
    let ws_fallback = events.iter().find_map(|ev| match ev {
        AdapterEvent::Item {
            id,
            tool_state: Some(ToolState::Completed),
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str() == "t-ws-text" => match execution.detail.as_deref() {
            Some(ToolDetail::WebSearch { sources, .. }) => Some(sources.as_slice().len()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(ws_fallback, Some(1));
}
