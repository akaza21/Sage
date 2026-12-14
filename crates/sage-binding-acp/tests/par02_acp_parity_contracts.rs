use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use sage_acp_core::{ConfiguredResourceRoot, NativeResourceMapper};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::SageRootId,
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanState, SafeResourceLocation,
        ToolCategory, ToolDetail,
    },
    lifecycle::ToolState,
};
use sage_binding_acp::{StandardAcpEvent as AdapterEvent, StandardAcpTranslator, profile_for};

const ANTIGRAVITY_FIXTURE: &str = include_str!("fixtures/antigravity-acp-turn.jsonl");
const OPENCODE_FIXTURE: &str = include_str!("fixtures/opencode-acp-turn.jsonl");

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sage-par02-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_mapper(dir: &Path) -> NativeResourceMapper {
    NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::parse("root-sandbox").unwrap(),
        canonical_native_root: dir.canonicalize().unwrap(),
    }])
    .unwrap()
}

fn rewrite_fixture_line(line: &str, old_root: &str, new_root: &Path) -> Value {
    let canonical = new_root.canonicalize().unwrap();
    let stripped = canonical.to_str().unwrap();
    let stripped = stripped.strip_prefix(r"\\?\").unwrap_or(stripped);
    let slash_path = stripped.replace('\\', "/");
    let old_escaped = old_root.replace('\\', r"\\");
    let old_slash = old_root.replace('\\', "/");
    // On Windows keep the leading `/X:/` form to exercise real Antigravity URI-drive stripping;
    // on Unix normalize all sandbox paths to forward-slash native paths.
    let leading_slash_replacement = if cfg!(windows) {
        format!("/{slash_path}")
    } else {
        slash_path.clone()
    };
    let native_sep_replacement = if cfg!(windows) {
        stripped.replace('\\', r"\\")
    } else {
        slash_path.clone()
    };
    let mut rewritten = line
        .replace(&format!("/{old_slash}"), &leading_slash_replacement)
        .replace(&old_slash, &slash_path)
        .replace(&old_escaped, &native_sep_replacement);
    if !cfg!(windows) {
        for name in ["sample.py", "hello.txt", "notes.md"] {
            rewritten = rewritten.replace(
                &format!("{slash_path}\\\\{name}"),
                &format!("{slash_path}/{name}"),
            );
        }
    }
    serde_json::from_str(&rewritten).expect("valid fixture json")
}

fn replay_fixture(
    harness_id: &str,
    session_id: &str,
    fixture: &str,
    old_root: &str,
    temp: &Path,
) -> Vec<AdapterEvent> {
    let mapper = temp_mapper(temp);
    let mut tr = StandardAcpTranslator::new(profile_for(harness_id).unwrap(), session_id).unwrap();
    tr.begin_prompt("prompt-1").unwrap();
    let mut all = Vec::new();
    for line in fixture.lines().filter(|l| !l.trim().is_empty()) {
        let frame = rewrite_fixture_line(line, old_root, temp);
        if frame.get("method").and_then(Value::as_str) != Some("session/update") {
            continue;
        }
        let upd = frame
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str);
        if matches!(
            upd,
            Some("available_commands_update" | "session_info_update")
        ) {
            continue;
        }
        all.extend(tr.translate_notification_value(frame, &mapper).unwrap());
    }
    all
}

fn assert_no_unavailable_file_locations(events: &[AdapterEvent], check_all_tools: bool) {
    for ev in events {
        match ev {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        locations,
                        ..
                    },
                ..
            } if check_all_tools
                || matches!(
                    category,
                    ToolCategory::Read
                        | ToolCategory::Edit
                        | ToolCategory::Create
                        | ToolCategory::Delete
                        | ToolCategory::Move
                ) =>
            {
                assert!(
                    !locations
                        .as_slice()
                        .iter()
                        .any(|l| matches!(l, SafeResourceLocation::Unavailable { .. })),
                    "unexpected Unavailable tool location on {category:?}: {locations:?}"
                );
            }
            AdapterEvent::Item {
                payload: NormalizedPayload::FileChangeDiff { resource, .. },
                ..
            } => {
                assert!(
                    !matches!(resource, SafeResourceLocation::Unavailable { .. }),
                    "unexpected Unavailable diff resource: {resource:?}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn antigravity_acp_fixture_parity_contract() {
    let temp = TempDir::new();
    fs::write(
        temp.path().join("sample.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    fs::write(temp.path().join("hello.txt"), "Hello, world!\n").unwrap();
    fs::write(temp.path().join("notes.md"), "# Notes\n").unwrap();

    let events = replay_fixture(
        "antigravity",
        "057a5675-b01f-4109-b884-18de917514e8",
        ANTIGRAVITY_FIXTURE,
        r"D:\SageWork\harness-parity\sandbox-antigravity",
        temp.path(),
    );
    assert_no_unavailable_file_locations(&events, true);

    let plans: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                payload: NormalizedPayload::PlanEntries { entries },
                ..
            } => Some(entries),
            _ => None,
        })
        .collect();
    assert!(plans.len() >= 2);
    assert!(
        plans
            .last()
            .unwrap()
            .as_slice()
            .iter()
            .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let done: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                tool_state: Some(ToolState::Completed),
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        execution,
                        locations,
                        ..
                    },
                ..
            } => Some((*category, execution, locations)),
            _ => None,
        })
        .collect();
    assert!(!done.iter().any(|(c, _, _)| *c == ToolCategory::Other));
    let execs: Vec<_> = done
        .iter()
        .filter(|(c, _, _)| *c == ToolCategory::Execute)
        .collect();
    assert_eq!(execs.len(), 5);
    assert!(execs.iter().all(|(_, ex, _)| ex.exit_code == Some(0)));
    assert!(done.iter().any(|(c, _, locs)| {
        *c == ToolCategory::Read
            && locs.as_slice().iter().any(|l| matches!(l, SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py"))
    }));
    assert!(done.iter().any(|(c, ex, _)| {
        *c == ToolCategory::Create
            && matches!(
                ex.detail.as_deref(),
                Some(ToolDetail::FileChange {
                    operation: FileChangeOperation::Created,
                    ..
                })
            )
    }));
    assert!(done.iter().any(|(c, ex, _)| {
        *c == ToolCategory::WebSearch
            && matches!(ex.detail.as_deref(), Some(ToolDetail::WebSearch { query, .. }) if query.as_str() == "mermaid flowchart syntax")
    }));
    assert!(done.iter().any(|(c, ex, _)| {
        *c == ToolCategory::Mcp
            && ex.mcp_server.as_deref().map(|s| s.as_str()) == Some("agent-desktop")
            && matches!(ex.detail.as_deref(), Some(ToolDetail::Mcp { tool, .. }) if tool.as_str() == "desktop_version")
    }));
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::ChildThreadItem {
            payload: NormalizedPayload::Collaboration { .. },
            ..
        }
    )));
}

#[test]
fn opencode_acp_fixture_parity_and_edge_contracts() {
    let temp = TempDir::new();
    fs::write(
        temp.path().join("sample.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    fs::write(temp.path().join("hello.txt"), "Hello, world!\n").unwrap();
    fs::write(temp.path().join("notes.md"), "# Notes\n").unwrap();

    let events = replay_fixture(
        "opencode",
        "ses_d8bcfdd67ffeYc03HRez2nP0Eq",
        OPENCODE_FIXTURE,
        r"D:\SageWork\harness-parity\sandbox-opencode",
        temp.path(),
    );
    assert_no_unavailable_file_locations(&events, false);

    let plans: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                payload: NormalizedPayload::PlanEntries { entries },
                ..
            } => Some(entries),
            _ => None,
        })
        .collect();
    assert_eq!(plans.len(), 2);
    assert!(
        plans[1]
            .as_slice()
            .iter()
            .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let done: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                tool_state: Some(ToolState::Completed),
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        execution,
                        output_summary,
                        ..
                    },
                ..
            } => Some((*category, execution, output_summary)),
            _ => None,
        })
        .collect();
    assert!(
        !done
            .iter()
            .any(|(c, _, _)| matches!(*c, ToolCategory::Other | ToolCategory::Think))
    );
    let bash: Vec<_> = done
        .iter()
        .filter(|(c, _, _)| *c == ToolCategory::Execute)
        .collect();
    assert_eq!(bash.len(), 4);
    assert!(bash.iter().all(|(_, ex, _)| ex.exit_code == Some(0)));
    assert!(done.iter().any(|(c, ex, _)| *c == ToolCategory::Read
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::Read {
                line_start: Some(1),
                line_end: Some(10)
            })
        )));
    assert!(done.iter().any(|(c, ex, _)| *c == ToolCategory::Search
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::Search {
                match_count: Some(1),
                ..
            })
        )));
    assert!(done.iter().any(|(c, ex, _)| *c == ToolCategory::Create
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::FileChange {
                operation: FileChangeOperation::Created,
                ..
            })
        )));
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::FilePair { old_text, new_text, .. } if old_text.is_empty() && new_text == "Hello, world!\n")));
    assert!(done.iter().any(|(c, ex, _)| *c == ToolCategory::WebSearch && matches!(ex.detail.as_deref(), Some(ToolDetail::WebSearch { sources, .. }) if sources.as_slice().first().is_some_and(|s| s.domain.as_str() == "mermaid.js.org"))));
    assert!(done.iter().any(|(c, ex, out)| *c == ToolCategory::Fetch && out.as_ref().is_some_and(|s| s.as_str().contains("Example Domain")) && matches!(ex.detail.as_deref(), Some(ToolDetail::WebFetch { url, content_type: Some(ct), .. }) if url.as_str() == "https://example.com" && ct.as_str().contains("text/html"))));
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::ChildThreadItem { payload: NormalizedPayload::Collaboration { model: Some(m), .. }, .. } if m.as_str() == "big-pickle")));
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::ChildLiveItem { role: Some(ChildTextRole::Assistant), payload: NormalizedPayload::Text { text, .. }, .. } if text.as_str() == "# Notes")));

    // Synthetic regressions: R3 (unknown tool with query stays Other), R7 (list_dir->List, question/lsp->Other,
    // MCP tool vs display_title, multi-file diff sum, unknown todowrite status, envelope exit code, cancelled).
    let mapper = temp_mapper(temp.path());
    let mut tr = StandardAcpTranslator::new(profile_for("antigravity").unwrap(), "s-edge").unwrap();
    tr.begin_prompt("p1").unwrap();
    let send = |tr: &mut StandardAcpTranslator, update: Value| {
        tr.translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-edge","update":update}}),
            &mapper,
        )
        .unwrap()
    };
    for (id, name, raw_in, expected) in [
        (
            "e1",
            "ToolSearch",
            json!({"query":"select:Read"}),
            ToolCategory::Other,
        ),
        (
            "e2",
            "codesearch",
            json!({"query":"fn main"}),
            ToolCategory::Other,
        ),
        ("e3", "list_dir", json!({}), ToolCategory::List),
        ("e4", "question", json!({}), ToolCategory::Other),
        ("e5", "lsp", json!({}), ToolCategory::Other),
    ] {
        let evs = send(
            &mut tr,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"name":name,"kind":"other","status":"completed","title":name,"rawInput":raw_in}),
        );
        assert!(evs.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { category, .. }, .. } if *category == expected)), "{name} -> {expected:?}");
    }
    let mcp_evs = send(
        &mut tr,
        json!({"sessionUpdate":"tool_call","toolCallId":"e-mcp","name":"call_mcp_tool","kind":"execute","status":"completed","title":"MCP Tool desktop_version","rawInput":{"ServerName":"agent-desktop","ToolName":"desktop_version","toolSummary":"Check desktop version"}}),
    );
    assert!(mcp_evs.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if matches!(execution.detail.as_deref(), Some(ToolDetail::Mcp { tool, display_title: Some(dt), .. }) if tool.as_str() == "desktop_version" && dt.as_str() == "Check desktop version"))));
    let p1 = temp.path().join("sample.py").canonicalize().unwrap();
    let p2 = temp.path().join("notes.md").canonicalize().unwrap();
    let multi = send(
        &mut tr,
        json!({"sessionUpdate":"tool_call","toolCallId":"e-multi","name":"edit_file","kind":"edit","status":"completed","content":[{"type":"diff","path":p1.to_str().unwrap(),"oldText":"a\n","newText":"a\nb\nc\n"},{"type":"diff","path":p2.to_str().unwrap(),"oldText":"x\n","newText":"x\ny\n"}]}),
    );
    assert!(multi.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if matches!(execution.detail.as_deref(), Some(ToolDetail::FileChange { additions: Some(3), deletions: Some(0), .. })))));
    let todo = send(
        &mut tr,
        json!({"sessionUpdate":"tool_call","toolCallId":"e-todo","title":"todowrite","kind":"other","status":"in_progress","rawInput":{"todos":[{"content":"Wait","status":"blocked"}]}}),
    );
    assert!(todo.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::PlanEntries { entries }, .. } if entries.as_slice().len() == 1 && entries.as_slice()[0].state == NormalizedPlanState::Pending)));
    let env_cmd = send(
        &mut tr,
        json!({"sessionUpdate":"tool_call","toolCallId":"e-env","name":"run_command","kind":"execute","status":"completed","title":"echo hi","rawInput":{"CommandLine":"echo hi"},"rawOutput":{"output":"Command exited with code 0.\n\nCommand output:\nhi\n"}}),
    );
    assert!(env_cmd.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if execution.exit_code == Some(0))));
    let cancel = send(
        &mut tr,
        json!({"sessionUpdate":"tool_call","toolCallId":"e-can","title":"bash","kind":"execute","status":"cancelled"}),
    );
    assert!(cancel.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(ToolState::Cancelled),
            ..
        }
    )));
}
