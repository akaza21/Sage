use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sage-par02-{}-{id}", std::process::id()));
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

fn temp_mapper(dir: &Path) -> NativeResourceMapper {
    let canonical = dir.canonicalize().expect("canonical dir");
    NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::parse("root-sandbox").expect("root id"),
        canonical_native_root: canonical,
    }])
    .expect("mapper")
}

fn rewrite_fixture_line(line: &str, old_root: &str, new_root: &Path) -> Value {
    let canonical = new_root.canonicalize().expect("canonical");
    let raw = canonical.to_str().expect("utf8 path");
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let win_escaped = stripped.replace('\\', r"\\");
    let slash_path = stripped.replace('\\', "/");
    let old_escaped = old_root.replace('\\', r"\\");
    let old_slash = old_root.replace('\\', "/");
    let rewritten = line
        .replace(&format!("/{old_slash}"), &format!("/{slash_path}"))
        .replace(&old_slash, &slash_path)
        .replace(&old_escaped, &win_escaped);
    serde_json::from_str(&rewritten).expect("valid fixture json")
}

fn replay_fixture(
    harness_id: &str,
    session_id: &str,
    fixture: &str,
    old_root: &str,
    temp: &Path,
) -> Vec<AdapterEvent> {
    let profile = profile_for(harness_id).expect("profile");
    let mapper = temp_mapper(temp);
    let mut translator = StandardAcpTranslator::new(profile, session_id).expect("translator");
    translator.begin_prompt("prompt-1").expect("begin prompt");
    let mut all = Vec::new();
    for line in fixture.lines().filter(|l| !l.trim().is_empty()) {
        let frame = rewrite_fixture_line(line, old_root, temp);
        if frame.get("method").and_then(Value::as_str) != Some("session/update") {
            continue;
        }
        if frame
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str)
            == Some("available_commands_update")
            || frame
                .pointer("/params/update/sessionUpdate")
                .and_then(Value::as_str)
                == Some("session_info_update")
        {
            continue;
        }
        let events = translator
            .translate_notification_value(frame, &mapper)
            .expect("translate fixture notification");
        all.extend(events);
    }
    all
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
    assert!(plans.len() >= 2, "update_steps emits initial + done plans");
    assert!(
        plans
            .last()
            .unwrap()
            .as_slice()
            .iter()
            .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let completed_tools: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                external_key,
                tool_state: Some(ToolState::Completed),
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        execution,
                        locations,
                        ..
                    },
                ..
            } => Some((external_key.as_str(), *category, execution, locations)),
            _ => None,
        })
        .collect();

    assert!(
        !completed_tools
            .iter()
            .any(|(_, cat, _, _)| *cat == ToolCategory::Other),
        "no tool misclassified as Other: {completed_tools:?}"
    );
    let exec_tools: Vec<_> = completed_tools
        .iter()
        .filter(|(_, cat, _, _)| *cat == ToolCategory::Execute)
        .collect();
    assert_eq!(exec_tools.len(), 5, "all 5 run_command calls complete");
    assert!(
        exec_tools
            .iter()
            .all(|(_, _, exec, _)| exec.exit_code == Some(0))
    );

    let read_tool = completed_tools
        .iter()
        .find(|(_, cat, _, _)| *cat == ToolCategory::Read)
        .expect("read_file completed");
    assert!(
        read_tool.3.as_slice().iter().any(|loc| matches!(
            loc,
            SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py"
        )),
        "leading /D:/ path maps to SafeResourceLocation::Resource: {:?}",
        read_tool.3
    );

    let create_tool = completed_tools
        .iter()
        .find(|(_, cat, _, _)| *cat == ToolCategory::Create)
        .expect("write_file promotes to Create");
    assert!(matches!(
        create_tool.2.detail.as_deref(),
        Some(ToolDetail::FileChange {
            operation: FileChangeOperation::Created,
            ..
        })
    ));

    let web_search = completed_tools
        .iter()
        .find(|(_, cat, _, _)| *cat == ToolCategory::WebSearch)
        .expect("search_web promotes to WebSearch");
    assert!(matches!(
        web_search.2.detail.as_deref(),
        Some(ToolDetail::WebSearch { query, .. }) if query.as_str() == "mermaid flowchart syntax"
    ));

    assert!(completed_tools.iter().any(|(_, cat, exec, _)| {
        *cat == ToolCategory::Mcp
            && exec.mcp_server.as_deref().map(|s| s.as_str()) == Some("agent-desktop")
            && matches!(exec.detail.as_deref(), Some(ToolDetail::Mcp { .. }))
    }));

    let diffs: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::FileChangeDiff {
                        resource,
                        operation,
                        ..
                    },
                ..
            } => Some((resource, *operation)),
            _ => None,
        })
        .collect();
    assert!(diffs.iter().any(|(res, op)| {
        *op == FileChangeOperation::Updated
            && matches!(res, SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py")
    }));
    assert!(diffs.iter().any(|(res, op)| {
        *op == FileChangeOperation::Created
            && matches!(res, SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "hello.txt")
    }));

    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::ChildThreadItem {
            payload: NormalizedPayload::Collaboration { .. },
            ..
        }
    )));

    // Verify envelope-only object rawOutput (no exit_code field) still extracts exit code.
    let profile = profile_for("antigravity").unwrap();
    let mapper = temp_mapper(temp.path());
    let mut tr = StandardAcpTranslator::new(profile, "s-env").unwrap();
    tr.begin_prompt("p1").unwrap();
    let evs = tr
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "s-env",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "cmd-env",
                        "name": "run_command",
                        "kind": "execute",
                        "status": "completed",
                        "title": "echo hi",
                        "rawInput": {"CommandLine": "echo hi"},
                        "rawOutput": {"output": "Command exited with code 0.\n\nCommand output:\nhi\n"}
                    }
                }
            }),
            &mapper,
        )
        .unwrap();
    assert!(evs.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall { execution, .. },
            ..
        } if execution.exit_code == Some(0)
    )));
}

#[test]
fn opencode_acp_fixture_parity_and_cancelled_state_contract() {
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
    assert_eq!(
        plans.len(),
        2,
        "todowrite emits in_progress + completed plan"
    );
    assert_eq!(plans[0].as_slice().len(), 3);
    assert!(
        plans[1]
            .as_slice()
            .iter()
            .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let completed_tools: Vec<_> = events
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
        !completed_tools
            .iter()
            .any(|(cat, _, _)| matches!(*cat, ToolCategory::Other | ToolCategory::Think)),
        "no OpenCode tool falls into Other or Think: {completed_tools:?}"
    );

    let bash_tools: Vec<_> = completed_tools
        .iter()
        .filter(|(cat, _, _)| *cat == ToolCategory::Execute)
        .collect();
    assert_eq!(bash_tools.len(), 4, "all 4 bash calls complete");
    assert!(
        bash_tools
            .iter()
            .all(|(_, exec, _)| exec.exit_code == Some(0))
    );

    assert!(completed_tools.iter().any(|(cat, exec, _)| {
        *cat == ToolCategory::Read
            && matches!(
                exec.detail.as_deref(),
                Some(ToolDetail::Read {
                    line_start: Some(1),
                    line_end: Some(10),
                })
            )
    }));

    assert!(completed_tools.iter().any(|(cat, exec, _)| {
        *cat == ToolCategory::Search
            && matches!(
                exec.detail.as_deref(),
                Some(ToolDetail::Search {
                    match_count: Some(1),
                    ..
                })
            )
    }));

    assert!(completed_tools.iter().any(|(cat, exec, _)| {
        *cat == ToolCategory::Create
            && matches!(
                exec.detail.as_deref(),
                Some(ToolDetail::FileChange {
                    operation: FileChangeOperation::Created,
                    ..
                })
            )
    }));
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                resource: SafeResourceLocation::Resource { resource },
                operation: FileChangeOperation::Created,
                ..
            },
            ..
        } if resource.relative_path.as_str() == "hello.txt"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::FilePair { new_text, old_text, .. }
            if old_text.is_empty() && new_text == "Hello, world!\n"
    )));

    assert!(completed_tools.iter().any(|(cat, exec, _)| {
        *cat == ToolCategory::WebSearch
            && matches!(
                exec.detail.as_deref(),
                Some(ToolDetail::WebSearch { sources, .. })
                    if !sources.as_slice().is_empty()
                        && sources.as_slice()[0].domain.as_str() == "mermaid.js.org"
            )
    }));

    assert!(completed_tools.iter().any(|(cat, exec, out)| {
        *cat == ToolCategory::Fetch
            && out
                .as_ref()
                .is_some_and(|s| s.as_str().contains("Example Domain"))
            && matches!(
                exec.detail.as_deref(),
                Some(ToolDetail::WebFetch { url, content_type: Some(ct), .. })
                    if url.as_str() == "https://example.com" && ct.as_str().contains("text/html")
            )
    }));

    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::ChildThreadItem {
            payload: NormalizedPayload::Collaboration { model: Some(model), .. },
            ..
        } if model.as_str() == "big-pickle"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        AdapterEvent::ChildLiveItem {
            role: Some(ChildTextRole::Assistant),
            payload: NormalizedPayload::Text { text, .. },
            ..
        } if text.as_str() == "# Notes"
    )));

    // Verify status: "cancelled" is accepted by parse_tool_state.
    let profile = profile_for("opencode").unwrap();
    let mapper = temp_mapper(temp.path());
    let mut tr = StandardAcpTranslator::new(profile, "s-cancel").unwrap();
    tr.begin_prompt("p1").unwrap();
    let evs = tr
        .translate_notification_value(
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "s-cancel",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "c1",
                        "title": "bash",
                        "kind": "execute",
                        "status": "cancelled"
                    }
                }
            }),
            &mapper,
        )
        .unwrap();
    assert!(evs.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(ToolState::Cancelled),
            ..
        }
    )));
}
