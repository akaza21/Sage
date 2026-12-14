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

fn assert_no_unavailable_file_locations(
    events: &[AdapterEvent],
    check_all_tools: bool,
    min_diffs: usize,
) {
    let mut diff_count = 0usize;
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
                diff_count += 1;
                assert!(
                    !matches!(resource, SafeResourceLocation::Unavailable { .. }),
                    "unexpected Unavailable diff resource: {resource:?}"
                );
            }
            _ => {}
        }
    }
    assert!(
        diff_count >= min_diffs,
        "expected at least {min_diffs} FileChangeDiff events, observed {diff_count}"
    );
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
    assert_no_unavailable_file_locations(&events, true, 2);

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
    assert_no_unavailable_file_locations(&events, false, 2);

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
    assert_eq!(plans[0].as_slice().len(), 3);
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
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::FilePair { old_text, new_text, .. } if old_text.is_empty() && new_text == "Hello, world!\n")));
    assert!(done.iter().any(|(c, ex, _)| *c == ToolCategory::WebSearch && matches!(ex.detail.as_deref(), Some(ToolDetail::WebSearch { sources, .. }) if sources.as_slice().first().is_some_and(|s| s.domain.as_str() == "mermaid.js.org"))));
    assert!(done.iter().any(|(c, ex, out)| *c == ToolCategory::Fetch && out.as_ref().is_some_and(|s| s.as_str().contains("Example Domain")) && matches!(ex.detail.as_deref(), Some(ToolDetail::WebFetch { url, content_type: Some(ct), .. }) if url.as_str() == "https://example.com" && ct.as_str().contains("text/html"))));
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::ChildThreadItem { payload: NormalizedPayload::Collaboration { model: Some(m), .. }, .. } if m.as_str() == "big-pickle")));
    assert!(events.iter().any(|e| matches!(e, AdapterEvent::ChildLiveItem { role: Some(ChildTextRole::Assistant), payload: NormalizedPayload::Text { text, .. }, .. } if text.as_str() == "# Notes")));

    // OpenCode-profile regressions: question/lsp/codesearch -> Other, unknown todowrite status -> Pending, cancelled state.
    let mapper = temp_mapper(temp.path());
    let mut oc = StandardAcpTranslator::new(profile_for("opencode").unwrap(), "s-oc").unwrap();
    oc.begin_prompt("p1").unwrap();
    let send_oc = |tr: &mut StandardAcpTranslator, update: Value| {
        tr.translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-oc","update":update}}),
            &mapper,
        )
        .unwrap()
    };
    for (id, name, raw_in, expected) in [
        (
            "oc1",
            "codesearch",
            json!({"query":"fn main"}),
            ToolCategory::Other,
        ),
        ("oc2", "question", json!({}), ToolCategory::Other),
        ("oc3", "lsp", json!({}), ToolCategory::Other),
    ] {
        let evs = send_oc(
            &mut oc,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"name":name,"kind":"other","status":"completed","title":name,"rawInput":raw_in}),
        );
        assert!(evs.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { category, .. }, .. } if *category == expected)), "{name} -> {expected:?}");
    }
    let todo = send_oc(
        &mut oc,
        json!({"sessionUpdate":"tool_call","toolCallId":"oc-todo","title":"todowrite","kind":"other","status":"in_progress","rawInput":{"todos":[{"content":"Wait","status":"blocked"}]}}),
    );
    assert!(todo.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::PlanEntries { entries }, .. } if entries.as_slice().len() == 1 && entries.as_slice()[0].state == NormalizedPlanState::Pending)));
    let cancel = send_oc(
        &mut oc,
        json!({"sessionUpdate":"tool_call","toolCallId":"oc-can","title":"bash","kind":"execute","status":"cancelled"}),
    );
    assert!(cancel.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(ToolState::Cancelled),
            ..
        }
    )));

    // Antigravity-profile regressions: R3 (ToolSearch stays Other),
    // MCP tool vs display_title, multi-file diffs, move_file original_resources, envelope exit code.
    let mut agy = StandardAcpTranslator::new(profile_for("antigravity").unwrap(), "s-agy").unwrap();
    agy.begin_prompt("p1").unwrap();
    let send_agy = |tr: &mut StandardAcpTranslator, update: Value| {
        tr.translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-agy","update":update}}),
            &mapper,
        )
        .unwrap()
    };
    let tool_search = send_agy(
        &mut agy,
        json!({"sessionUpdate":"tool_call","toolCallId":"a1","name":"ToolSearch","kind":"other","status":"completed","title":"ToolSearch","rawInput":{"query":"select:Read"}}),
    );
    assert!(tool_search.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall {
                category: ToolCategory::Other,
                ..
            },
            ..
        }
    )));
    let mcp_evs = send_agy(
        &mut agy,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-mcp","name":"call_mcp_tool","kind":"execute","status":"completed","title":"MCP Tool desktop_version","rawInput":{"ServerName":"agent-desktop","ToolName":"desktop_version","toolSummary":"Check desktop version"}}),
    );
    assert!(mcp_evs.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if matches!(execution.detail.as_deref(), Some(ToolDetail::Mcp { tool, display_title: Some(dt), .. }) if tool.as_str() == "desktop_version" && dt.as_str() == "Check desktop version"))));
    let p1 = temp.path().join("sample.py").canonicalize().unwrap();
    let p2 = temp.path().join("notes.md").canonicalize().unwrap();
    let multi = send_agy(
        &mut agy,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-multi","name":"edit_file","kind":"edit","status":"completed","content":[{"type":"diff","path":p1.to_str().unwrap(),"oldText":"a\n","newText":"a\nb\nc\n"},{"type":"diff","path":p2.to_str().unwrap(),"oldText":"x\n","newText":"x\ny\n"}]}),
    );
    // Shared store computes summed counts from FileChangeDiffs; translator emits per-file diffs with None on ToolDetail.
    assert!(multi.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if matches!(execution.detail.as_deref(), Some(ToolDetail::FileChange { additions: None, deletions: None, .. })))));
    let multi_diffs: Vec<_> = multi
        .iter()
        .filter_map(|e| match e {
            AdapterEvent::Item {
                payload:
                    NormalizedPayload::FileChangeDiff {
                        resource: SafeResourceLocation::Resource { resource },
                        additions,
                        deletions,
                        ..
                    },
                ..
            } => Some((resource.relative_path.as_str(), *additions, *deletions)),
            _ => None,
        })
        .collect();
    assert_eq!(
        multi_diffs,
        vec![
            ("sample.py", Some(2), Some(0)),
            ("notes.md", Some(1), Some(0))
        ]
    );
    let move_evs = send_agy(
        &mut agy,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-move","name":"move_file","kind":"move","status":"completed","locations":[{"path":p2.to_str().unwrap()}],"rawInput":{"old_path":p1.to_str().unwrap(),"new_path":p2.to_str().unwrap()}}),
    );
    assert!(move_evs.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::ToolCall { category: ToolCategory::Move, execution, .. },
            ..
        } if matches!(
            execution.detail.as_deref(),
            Some(ToolDetail::FileChange { original_resources, .. })
                if original_resources.as_slice().iter().any(|l| matches!(l, SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == "sample.py"))
        )
    )));
    let env_cmd = send_agy(
        &mut agy,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-env","name":"run_command","kind":"execute","status":"completed","title":"echo hi","rawInput":{"CommandLine":"echo hi"},"rawOutput":{"output":"Command exited with code 0.\n\nCommand output:\nhi\n"}}),
    );
    assert!(env_cmd.iter().any(|e| matches!(e, AdapterEvent::Item { payload: NormalizedPayload::ToolCall { execution, .. }, .. } if execution.exit_code == Some(0))));
}

#[test]
fn pending_write_budget_rejection_and_eviction_release_contract() {
    let temp = TempDir::new();
    let mapper = temp_mapper(temp.path());
    let mut tr = StandardAcpTranslator::new(profile_for("opencode").unwrap(), "s-budget").unwrap();
    tr.begin_prompt("p-budget").unwrap();
    let big_body = "x".repeat(220 * 1024);

    // 1. Fill ~880 KiB of the 1 MiB pending-write budget across 4 tools declined via permission
    //    (terminal in the ledger without running finalize_write_create).
    for i in 0..4 {
        let id = format!("w-hold-{i}");
        let file = temp.path().join(format!("hold-{i}.txt"));
        tr.translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
                "sessionUpdate":"tool_call","toolCallId":id,"title":"write","kind":"edit","status":"in_progress",
                "rawInput":{"filePath":file.to_str().unwrap(),"content":big_body}
            }}}),
            &mapper,
        )
        .unwrap();
        let req_id = format!("perm-{i}");
        tr.translate_permission_request_value(json!({
            "id": req_id, "method": "session/request_permission",
            "params": {"sessionId":"s-budget","toolCall":{"toolCallId":id,"title":"write","kind":"edit"},"options":[{"optionId":"deny","name":"Deny","kind":"reject_once"}]}
        }))
        .unwrap();
        tr.permission_decline_committed(&req_id).unwrap();
    }

    // 2. A 5th 220 KiB write exceeds the 1 MiB cap -> rejected; subsequent small updates and
    //    completion must NOT re-buffer or synthesize a created diff.
    let rej_file = temp.path().join("rejected.txt");
    fs::write(&rej_file, "tiny retry").unwrap();
    tr.translate_notification_value(
        json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
            "sessionUpdate":"tool_call","toolCallId":"w-rej","title":"write","kind":"edit","status":"in_progress",
            "rawInput":{"filePath":rej_file.to_str().unwrap(),"content":big_body}
        }}}),
        &mapper,
    )
    .unwrap();
    tr.translate_notification_value(
        json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
            "sessionUpdate":"tool_call_update","toolCallId":"w-rej","status":"in_progress",
            "rawInput":{"filePath":rej_file.to_str().unwrap(),"content":"tiny retry"}
        }}}),
        &mapper,
    )
    .unwrap();
    let rej_done = tr
        .translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
                "sessionUpdate":"tool_call_update","toolCallId":"w-rej","status":"completed",
                "rawOutput":{"metadata":{"exists":false}}
            }}}),
            &mapper,
        )
        .unwrap();
    assert!(!rej_done.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff { .. },
            ..
        }
    )));

    // 3. Push 512 completed tools to evict the 4 held writes and release their 880 KiB budget.
    for i in 0..512 {
        tr.translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
                "sessionUpdate":"tool_call","toolCallId":format!("fill-{i}"),"title":"read","kind":"read","status":"completed"
            }}}),
            &mapper,
        )
        .unwrap();
    }

    // 4. After eviction frees the budget, a new 220 KiB write buffers and synthesizes its Created diff.
    let ok_file = temp.path().join("after-evict.txt");
    fs::write(&ok_file, &big_body).unwrap();
    tr.translate_notification_value(
        json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
            "sessionUpdate":"tool_call","toolCallId":"w-ok","title":"write","kind":"edit","status":"in_progress",
            "rawInput":{"filePath":ok_file.to_str().unwrap(),"content":big_body}
        }}}),
        &mapper,
    )
    .unwrap();
    let ok_done = tr
        .translate_notification_value(
            json!({"method":"session/update","params":{"sessionId":"s-budget","update":{
                "sessionUpdate":"tool_call_update","toolCallId":"w-ok","status":"completed",
                "rawOutput":{"metadata":{"exists":false}}
            }}}),
            &mapper,
        )
        .unwrap();
    assert!(ok_done.iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                resource: SafeResourceLocation::Resource { resource },
                operation: FileChangeOperation::Created,
                ..
            },
            ..
        } if resource.relative_path.as_str() == "after-evict.txt"
    )));
}
