//! Black-box contract tests for PAR-04 Codex binding parity.
//!
//! Contracts locked in:
//! 1. Replaying the scrubbed captured Codex app-server turn normalizes `webSearch[search]` structured
//!    sources, `webSearch[openPage]` -> `Fetch` + `WebFetch`, `fileChange(add)` -> `Create` +
//!    `FileChangeDiff` (including in-progress start), `fileChange(delete)` -> `Delete`,
//!    `mcpToolCall` `display_title` + `read_only`, unwrapped PowerShell `display_command`,
//!    read-only PowerShell explore (`Get-ChildItem` -> `List`, `Select-String` -> `Search`,
//!    `Get-Content` -> `Read`), `turn/plan/updated` `failed`/`skipped`/`cancelled` states,
//!    empty-summary `reasoning` stub with `duration_ms`, `agentMessage` `phase`, and
//!    `subAgentActivity` `model`/`reasoning_effort`/`operation`.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_acp_core::{InstalledHarness, NoResources, Prompt, ResourceMapper};
use sage_acp_protocol::{
    codex_protocol::PINNED_CODEX_VERSION,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId},
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanState, SafeResourceRef, TextPhase,
        ToolCategory, ToolDetail, UnavailableResourceReason,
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
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let norm = absolute_path.replace('\\', "/");
        let rel = norm
            .strip_prefix("D:/repo/")
            .ok_or(UnavailableResourceReason::Foreign)?;
        if rel == "obsolete.txt" {
            return Err(UnavailableResourceReason::Missing);
        }
        SafeResourceRef::new(SageRootId::parse("root-par04").expect("valid root"), rel)
            .map_err(|_| UnavailableResourceReason::Unsupported)
    }

    fn map_missing_display(&self, absolute_path: &str) -> Option<SafeResourceRef> {
        let norm = absolute_path.replace('\\', "/");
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
            version: None,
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
        .expect("thread bound");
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

#[test]
fn par04_captured_codex_turn_parity_contracts() {
    let mut adapter = live_adapter();
    let mut events = Vec::new();
    for line in CODEX_FIXTURE.lines().filter(|l| !l.trim().is_empty()) {
        let disp = adapter
            .ingest(line.as_bytes(), &RepoMapper)
            .unwrap_or_else(|err| panic!("ingest failed ({err:?}) on line: {line}"));
        if let IngressDisposition::Events(batch) = disp {
            events.extend(batch);
        }
    }

    // 1. webSearch[search] has structured sources (>= 5).
    let ws_sources = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ToolCall {
                    category: ToolCategory::WebSearch,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with("ws_search") => match execution.detail.as_deref() {
            Some(ToolDetail::WebSearch { query, sources }) => {
                Some((query.as_str().to_owned(), sources.as_slice().len()))
            }
            _ => None,
        },
        _ => None,
    });
    assert_eq!(ws_sources, Some(("mermaid flowchart syntax".into(), 5)));

    // 2. webSearch[openPage] -> Fetch + ToolDetail::WebFetch.
    let fetch = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with("ws_open") => match execution.detail.as_deref() {
            Some(ToolDetail::WebFetch { url, title, .. }) => Some((
                *category,
                url.as_str().to_owned(),
                title.as_ref().map(|t| t.as_str().to_owned()),
            )),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(
        fetch,
        Some((
            ToolCategory::Fetch,
            "https://example.com".into(),
            Some("Example Domain".into())
        ))
    );

    // 3. fileChange(add) -> in-progress started + Create + ToolDetail::FileChange + FileChangeDiff.
    let started_create = events.iter().any(|ev| {
        matches!(
            ev,
            IncomingEvent::Item {
                id,
                lifecycle: ItemLifecycle::Started,
                tool_state: Some(ToolState::InProgress),
                payload: NormalizedPayload::ToolCall {
                    category: ToolCategory::Create,
                    ..
                },
                ..
            } if id.external_id.as_str().ends_with("fc_add:edit")
        )
    });
    assert!(
        started_create,
        "fileChange(add) must emit in-progress Create tool on item/started"
    );
    let completed_create = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ToolCall {
                    category,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with("fc_add:edit") => {
            Some((*category, execution.detail.clone()))
        }
        _ => None,
    });
    assert!(matches!(
        completed_create,
        Some((
            ToolCategory::Create,
            Some(detail)
        )) if matches!(
            detail.as_ref(),
            ToolDetail::FileChange {
                operation: FileChangeOperation::Created,
                additions: Some(1),
                deletions: Some(0),
                ..
            }
        )
    ));
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::FileChangeDiff {
                operation: FileChangeOperation::Created,
                ..
            },
            ..
        } if id.external_id.as_str().ends_with("fc_add")
    )));

    // 4. fileChange(delete) -> Delete.
    assert!(events.iter().any(|ev| matches!(
        ev,
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::ToolCall {
                category: ToolCategory::Delete,
                ..
            },
            ..
        } if id.external_id.as_str().ends_with("fc_del:edit")
    )));

    // 5. mcpToolCall display_title and read_only.
    let mcp = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if id.external_id.as_str().ends_with("mcp_1") => execution.detail.clone(),
        _ => None,
    });
    assert!(matches!(
        mcp.as_deref(),
        Some(ToolDetail::Mcp {
            server,
            tool,
            display_title: Some(title),
            read_only: true,
        }) if server.as_str() == "node_repl"
            && tool.as_str() == "js"
            && title.as_str() == "Verifying the three sandbox changes without writing files"
    ));

    // 6. Unwrapped PowerShell display_command == Some("git status").
    let git_cmd = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ToolCall {
                    category: ToolCategory::Execute,
                    execution,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with("exec_git") => match execution.detail.as_deref() {
            Some(ToolDetail::Execute { display_command }) => {
                display_command.as_ref().map(|c| c.as_str().to_owned())
            }
            _ => None,
        },
        _ => None,
    });
    assert_eq!(git_cmd.as_deref(), Some("git status"));

    // 7. Read-only explore classification: Get-ChildItem -> List, Select-String -> Search, Get-Content -> Read.
    for (suffix, expected_cat) in [
        ("exec_gci", ToolCategory::List),
        ("exec_search", ToolCategory::Search),
        ("exec_read", ToolCategory::Read),
    ] {
        let got = events.iter().find_map(|ev| match ev {
            IncomingEvent::Item {
                id,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::ToolCall { category, .. },
                ..
            } if id.external_id.as_str().ends_with(suffix) => Some(*category),
            _ => None,
        });
        assert_eq!(got, Some(expected_cat), "command {suffix}");
    }
    let child_gc_cat = events.iter().find_map(|ev| match ev {
        IncomingEvent::ChildLiveItem {
            item_id,
            payload: NormalizedPayload::ToolCall { category, .. },
            ..
        } if item_id.as_str() == "exec_child_gc" => Some(*category),
        _ => None,
    });
    assert_eq!(child_gc_cat, Some(ToolCategory::Read));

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
        .expect("plan entries emitted");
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
    let reasoning_ms = events.iter().find_map(|ev| match ev {
        IncomingEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            payload:
                NormalizedPayload::ThoughtSummary {
                    summary,
                    duration_ms,
                    ..
                },
            ..
        } if id.external_id.as_str().ends_with("rs_1") && summary.as_str().is_empty() => {
            *duration_ms
        }
        _ => None,
    });
    assert_eq!(reasoning_ms, Some(1080));

    // 10. agentMessage propagates phase (Commentary and FinalAnswer).
    let phases: Vec<(String, Option<TextPhase>)> = events
        .iter()
        .filter_map(|ev| match ev {
            IncomingEvent::Item {
                id,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::Text { phase, .. },
                ..
            } if id.external_id.as_str().ends_with("msg_commentary")
                || id.external_id.as_str().ends_with("msg_final") =>
            {
                Some((
                    id.external_id
                        .as_str()
                        .rsplit(':')
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                    *phase,
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        phases,
        vec![
            ("msg_commentary".into(), Some(TextPhase::Commentary)),
            ("msg_final".into(), Some(TextPhase::FinalAnswer)),
        ]
    );

    // 11. subAgentActivity preserves model, reasoning_effort, and operation.
    let subagent = events.iter().any(|ev| {
        matches!(
            ev,
            IncomingEvent::ChildThreadItem {
                payload: NormalizedPayload::Collaboration {
                    operation: Some(op),
                    model: Some(model),
                    reasoning_effort: Some(effort),
                    ..
                },
                ..
            } if op.as_str() == "started"
                && model.as_str() == "gpt-6.3-astra"
                && effort.as_str() == "xhigh"
        )
    });
    assert!(
        subagent,
        "subAgentActivity must preserve operation, model, and reasoning_effort"
    );

    // Z1: mutating commands inside unknown commandActions must stay ToolCategory::Execute
    // (never Read/Search/List, which would skip workspace capture).
    let mut adapter = live_adapter();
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
        let disp = adapter
            .ingest(&serde_json::to_vec(&msg).unwrap(), &RepoMapper)
            .expect("ingest mutating cmd");
        let IngressDisposition::Events(batch) = disp else {
            panic!("expected events for {cmd:?}");
        };
        let cat = batch.iter().find_map(|ev| match ev {
            IncomingEvent::Item {
                id: item_id,
                payload: NormalizedPayload::ToolCall { category, .. },
                ..
            } if item_id.external_id.as_str().ends_with(&id) => Some(*category),
            _ => None,
        });
        assert_eq!(
            cat,
            Some(ToolCategory::Execute),
            "Z1: mutating command {cmd:?} must classify as Execute, not {cat:?}"
        );
    }
}
