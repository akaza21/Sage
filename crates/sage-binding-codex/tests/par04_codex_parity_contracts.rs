//! Black-box contract tests for PAR-04 Codex binding parity + Z1 mutating-shell safety.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_acp_core::{InstalledHarness, NoResources, Prompt, ResourceMapper};
use sage_acp_protocol::{
    codex_protocol::PINNED_CODEX_VERSION,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId},
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanState, SafeResourceRef, TextPhase,
        ToolCategory, ToolDetail, ToolExecution, UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_binding_codex::{
    CodexAdapter, IncomingEvent, IngressDisposition, admit_discovered_codex_with_config_dir,
    startup_codex_binding_registration,
};
use serde_json::json;

const CODEX_FIXTURE: &str = include_str!("fixtures/codex-app-server-turn.jsonl");

struct RepoMapper;

impl ResourceMapper for RepoMapper {
    fn map_existing(&self, abs: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let norm = abs.replace('\\', "/");
        let rel = norm
            .strip_prefix("D:/repo/")
            .ok_or(UnavailableResourceReason::Foreign)?;
        if rel == "obsolete.txt" {
            return Err(UnavailableResourceReason::Missing);
        }
        SafeResourceRef::new(SageRootId::parse("root-par04").expect("valid root"), rel)
            .map_err(|_| UnavailableResourceReason::Unsupported)
    }

    fn map_missing_display(&self, abs: &str) -> Option<SafeResourceRef> {
        let norm = abs.replace('\\', "/");
        let rel = norm.strip_prefix("D:/repo/")?;
        SafeResourceRef::new(SageRootId::parse("root-par04").expect("valid root"), rel).ok()
    }
}

fn live_adapter() -> CodexAdapter {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sage-par04-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).expect("temp dir");
    #[cfg(windows)]
    let exe = {
        let pkg = dir.join("node_modules/@openai/codex");
        fs::create_dir_all(&pkg).expect("pkg dir");
        fs::write(pkg.join("package.json"), br#"{"name":"@openai/codex"}"#).expect("pkg json");
        let path = dir.join("codex.cmd");
        sage_test_support::test_executable::write(
            &path,
            format!("@echo off\r\necho codex-cli {PINNED_CODEX_VERSION}\r\n"),
        )
        .expect("cmd fixture");
        path
    };
    #[cfg(not(windows))]
    let exe = {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("codex");
        sage_test_support::test_executable::write(
            &path,
            format!("#!/bin/sh\necho codex-cli {PINNED_CODEX_VERSION}\n"),
        )
        .expect("sh fixture");
        let mut perms = fs::metadata(&path).expect("meta").permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&path, perms).expect("chmod");
        path
    };
    let reg = startup_codex_binding_registration();
    assert!(admit_discovered_codex_with_config_dir(
        &reg,
        Some(InstalledHarness {
            id: "codex",
            executable: exe,
            version: None
        }),
        None,
    ));
    let binding = reg.refresh().expect("admitted binding");
    let _ = fs::remove_dir_all(&dir);

    let mut adapter = CodexAdapter::from_admitted_binding(
        &binding,
        RuntimeEpoch::new(1).expect("epoch"),
        SageAgentSessionId::parse("par04-session").expect("session"),
    );
    adapter.initialize(1).expect("init req");
    let init_resp = json!({
        "id": 1,
        "result": {
            "userAgent": format!("sage/{PINNED_CODEX_VERSION} (Windows 10.0; x86_64) unknown"),
            "codexHome": if cfg!(windows) { r"C:\Users\user\.codex" } else { "/tmp/codex-home" }
        }
    });
    adapter
        .ingest(&serde_json::to_vec(&init_resp).unwrap(), &NoResources)
        .expect("init ok");
    let root = adapter
        .project_root(if cfg!(windows) {
            r"D:\repo".into()
        } else {
            "/repo".into()
        })
        .expect("root");
    adapter.start(2, &root, None).expect("start req");
    adapter
        .ingest(
            br#"{"id":2,"result":{"thread":{"id":"thread-par04"}}}"#,
            &NoResources,
        )
        .expect("thread");
    let prompt = Prompt::new("prompt", "run parity").expect("prompt");
    let client = RequiredText::new("client", "client-par04").expect("client");
    adapter.prompt(3, &prompt, &client).expect("prompt req");
    let started = json!({
        "method": "turn/started",
        "params": { "threadId": "thread-par04", "turn": { "id": "turn-par04", "status": "inProgress" } }
    });
    adapter
        .ingest(&serde_json::to_vec(&started).unwrap(), &NoResources)
        .expect("turn started");
    adapter
}

fn completed_tool<'a>(
    events: &'a [IncomingEvent],
    suffix: &str,
) -> Option<(ToolCategory, &'a ToolExecution, Option<&'a str>)> {
    events.iter().rev().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    output_summary,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with(suffix) => Some((
            *category,
            execution,
            output_summary.as_ref().map(|s| s.as_str()),
        )),
        _ => None,
    })
}

#[test]
fn par04_captured_codex_turn_parity_contracts() {
    let mut adapter = live_adapter();
    let mut events = Vec::new();
    for line in CODEX_FIXTURE.lines().filter(|l| !l.trim().is_empty()) {
        if let IngressDisposition::Events(batch) = adapter
            .ingest(line.as_bytes(), &RepoMapper)
            .unwrap_or_else(|err| panic!("ingest failed ({err:?}) on line: {line}"))
        {
            events.extend(batch);
        }
    }

    // 1. webSearch[search] has structured sources (>= 5) and no raw JSON in output_summary (Z5).
    let (ws_cat, ws_exec, ws_out) = completed_tool(&events, "ws_search").expect("ws_search");
    assert_eq!(ws_cat, ToolCategory::WebSearch);
    assert!(
        ws_out.is_none(),
        "Z5: webSearch with parsed sources must not dump raw JSON into output_summary"
    );
    assert!(matches!(
        ws_exec.detail.as_deref(),
        Some(ToolDetail::WebSearch { query, sources })
            if query.as_str() == "mermaid flowchart syntax" && sources.as_slice().len() == 5
    ));

    // 2. webSearch[openPage] -> Fetch + ToolDetail::WebFetch.
    let (open_cat, open_exec, _) = completed_tool(&events, "ws_open").expect("ws_open");
    assert_eq!(open_cat, ToolCategory::Fetch);
    assert!(matches!(
        open_exec.detail.as_deref(),
        Some(ToolDetail::WebFetch { url, title, .. })
            if url.as_str() == "https://example.com"
                && title.as_ref().map(|t| t.as_str()) == Some("Example Domain")
    ));

    // 3. fileChange(add) -> in-progress started + Create + FileChange detail + FileChangeDiff.
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Started,
            tool_state: Some(ToolState::InProgress),
            payload: NormalizedPayload::ToolCall { category: ToolCategory::Create, .. },
            ..
        } if id.external_id.as_str().ends_with("fc_add:edit")
    )));
    let (add_cat, add_exec, _) = completed_tool(&events, "fc_add:edit").expect("fc_add");
    assert_eq!(add_cat, ToolCategory::Create);
    assert!(matches!(
        add_exec.detail.as_deref(),
        Some(ToolDetail::FileChange {
            operation: FileChangeOperation::Created,
            additions: Some(1),
            deletions: Some(0),
            ..
        })
    ));
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::FileChangeDiff { operation: FileChangeOperation::Created, .. },
            ..
        } if id.external_id.as_str().ends_with("fc_add")
    )));

    // 4. fileChange(delete) -> Delete.
    assert_eq!(
        completed_tool(&events, "fc_del:edit").map(|t| t.0),
        Some(ToolCategory::Delete)
    );

    // 5. mcpToolCall display_title and read_only.
    let (_, mcp_exec, _) = completed_tool(&events, "mcp_1").expect("mcp_1");
    assert!(matches!(
        mcp_exec.detail.as_deref(),
        Some(ToolDetail::Mcp { server, tool, display_title: Some(t), read_only: true })
            if server.as_str() == "node_repl"
                && tool.as_str() == "js"
                && t.as_str() == "Verifying the three sandbox changes without writing files"
    ));

    // 6. Unwrapped PowerShell display_command == Some("git status").
    let (git_cat, git_exec, _) = completed_tool(&events, "exec_git").expect("exec_git");
    assert_eq!(git_cat, ToolCategory::Execute);
    assert!(matches!(
        git_exec.detail.as_deref(),
        Some(ToolDetail::Execute { display_command: Some(c) }) if c.as_str() == "git status"
    ));

    // 7. Read-only explore classification + child Get-Content.
    for (suffix, want) in [
        ("exec_gci", ToolCategory::List),
        ("exec_search", ToolCategory::Search),
        ("exec_read", ToolCategory::Read),
    ] {
        assert_eq!(
            completed_tool(&events, suffix).map(|t| t.0),
            Some(want),
            "{suffix}"
        );
    }
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::ChildLiveItem {
            item_id,
            payload: NormalizedPayload::ToolCall { category: ToolCategory::Read, .. },
            ..
        } if item_id.as_str() == "exec_child_gc"
    )));

    // 8. turn/plan/updated preserves failed / skipped / cancelled states.
    let plan_states: Vec<NormalizedPlanState> = events
        .iter()
        .find_map(|ev| match ev {
            IncomingEvent::Item {
                payload: NormalizedPayload::PlanEntries { entries },
                ..
            } => Some(entries.as_slice().iter().map(|e| e.state).collect()),
            _ => None,
        })
        .expect("plan entries");
    assert_eq!(
        plan_states,
        vec![
            NormalizedPlanState::Completed,
            NormalizedPlanState::Failed,
            NormalizedPlanState::Skipped,
            NormalizedPlanState::Skipped,
        ]
    );

    // 9. Empty-summary reasoning stub preserves duration_ms == 1080.
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::ThoughtSummary { summary, duration_ms: Some(1080), .. },
            ..
        } if id.external_id.as_str().ends_with("rs_1") && summary.as_str().is_empty()
    )));

    // 10. agentMessage phase + subAgentActivity model/effort/operation.
    for (suffix, want) in [
        ("msg_commentary", Some(TextPhase::Commentary)),
        ("msg_final", Some(TextPhase::FinalAnswer)),
    ] {
        assert!(events.iter().any(|ev| matches!(
            ev,
            IncomingEvent::Item {
                id,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::Text { phase, .. },
                ..
            } if id.external_id.as_str().ends_with(suffix) && *phase == want
        )));
    }
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::ChildThreadItem {
            payload: NormalizedPayload::Collaboration {
                operation: Some(op),
                model: Some(model),
                reasoning_effort: Some(effort),
                ..
            },
            ..
        } if op.as_str() == "started" && model.as_str() == "gpt-6.3-astra" && effort.as_str() == "xhigh"
    )));

    // 11. Z1: mutating commands inside unknown commandActions must stay ToolCategory::Execute.
    let mut neg = live_adapter();
    for (idx, cmd) in [
        "del foo.txt | Select-String x",
        "Stop-Process -Name x | Select-String y",
        "grep -rl foo . | xargs sed -i s/a/b/",
        "rg --files | xargs rm",
        "rg foo & del x",
        "Select-String x f\ndel y",
        "Get-Content (ri x)",
        "Get-Content $(del x)",
        "gci *.log | ri",
        "ls | Rename-Item a b",
        "Get-Content x | Set-Content y",
        "ls; rm -rf x",
        "Get-Content a > b",
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("mut_{idx}");
        let msg = json!({
            "method": "item/completed",
            "params": {
                "threadId": "thread-par04",
                "turnId": "turn-par04",
                "item": {
                    "type": "commandExecution",
                    "id": id,
                    "command": cmd,
                    "cwd": "D:\\repo",
                    "status": "completed",
                    "commandActions": [{"type": "unknown", "command": cmd}],
                    "aggregatedOutput": "",
                    "exitCode": 0
                }
            }
        });
        let IngressDisposition::Events(batch) = neg
            .ingest(&serde_json::to_vec(&msg).unwrap(), &RepoMapper)
            .expect("ingest")
        else {
            panic!("expected events for {cmd:?}");
        };
        assert_eq!(
            completed_tool(&batch, &id).map(|t| t.0),
            Some(ToolCategory::Execute),
            "{cmd:?}"
        );
    }
}
