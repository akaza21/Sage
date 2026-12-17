use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use sage_acp_core::{ConfiguredResourceRoot, NativeResourceMapper};
use sage_acp_protocol::{
    codex_protocol::ChildTextRole,
    contract::{BoundedVec, SafeText, SageRootId},
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanEntry, NormalizedPlanState,
        SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution,
    },
    lifecycle::ToolState,
};
use sage_binding_acp::{StandardAcpEvent as Ev, StandardAcpTranslator, profile_for};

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

fn seed_sandbox(dir: &Path) {
    fs::write(dir.join("sample.py"), "def add(a, b):\n    return a + b\n").unwrap();
    fs::write(dir.join("hello.txt"), "Hello, world!\n").unwrap();
    fs::write(dir.join("notes.md"), "# Notes\n").unwrap();
}

fn temp_mapper(dir: &Path) -> NativeResourceMapper {
    NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::parse("root-sandbox").unwrap(),
        canonical_native_root: dir.canonicalize().unwrap(),
    }])
    .unwrap()
}

fn send_upd(
    tr: &mut StandardAcpTranslator,
    sid: &str,
    mapper: &NativeResourceMapper,
    update: Value,
) -> Vec<Ev> {
    tr.translate_notification_value(
        json!({"method":"session/update","params":{"sessionId":sid,"update":update}}),
        mapper,
    )
    .unwrap()
}

fn replay_fixture(
    harness_id: &str,
    session_id: &str,
    fixture: &str,
    old_root: &str,
    temp: &Path,
) -> Vec<Ev> {
    let mapper = temp_mapper(temp);
    let mut tr = StandardAcpTranslator::new(profile_for(harness_id).unwrap(), session_id).unwrap();
    tr.begin_prompt("prompt-1").unwrap();
    let canonical = temp.canonicalize().unwrap();
    let raw = canonical.to_str().unwrap();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let slash = stripped.replace('\\', "/");
    let (old_esc, old_sl) = (old_root.replace('\\', r"\\"), old_root.replace('\\', "/"));
    let lead = if cfg!(windows) {
        format!("/{slash}")
    } else {
        slash.clone()
    };
    let nat = if cfg!(windows) {
        stripped.replace('\\', r"\\")
    } else {
        slash.clone()
    };
    let mut all = Vec::new();
    for line in fixture.lines().filter(|l| !l.trim().is_empty()) {
        let mut s = line
            .replace(&format!("/{old_sl}"), &lead)
            .replace(&old_sl, &slash)
            .replace(&old_esc, &nat);
        if !cfg!(windows) {
            for f in ["sample.py", "hello.txt", "notes.md"] {
                s = s.replace(&format!("{slash}\\\\{f}"), &format!("{slash}/{f}"));
            }
        }
        let frame: Value = serde_json::from_str(&s).expect("valid fixture json");
        if frame.get("method").and_then(Value::as_str) != Some("session/update") {
            continue;
        }
        if matches!(
            frame
                .pointer("/params/update/sessionUpdate")
                .and_then(Value::as_str),
            Some("available_commands_update" | "session_info_update")
        ) {
            continue;
        }
        all.extend(tr.translate_notification_value(frame, &mapper).unwrap());
    }
    all
}

fn plan_lists(events: &[Ev]) -> Vec<&BoundedVec<NormalizedPlanEntry, 128>> {
    events
        .iter()
        .filter_map(|e| match e {
            Ev::Item {
                payload: NormalizedPayload::PlanEntries { entries },
                ..
            } => Some(entries),
            _ => None,
        })
        .collect()
}

type DoneTool<'a> = (
    ToolCategory,
    &'a ToolExecution,
    &'a [SafeResourceLocation],
    Option<&'a str>,
);

fn completed_tools(events: &[Ev]) -> Vec<DoneTool<'_>> {
    events
        .iter()
        .filter_map(|e| match e {
            Ev::Item {
                tool_state: Some(ToolState::Completed),
                payload:
                    NormalizedPayload::ToolCall {
                        category,
                        execution,
                        locations,
                        output_summary,
                        ..
                    },
                ..
            } => Some((
                *category,
                execution,
                locations.as_slice(),
                output_summary.as_ref().map(SafeText::as_str),
            )),
            _ => None,
        })
        .collect()
}

fn has_rel(loc: &SafeResourceLocation, rel: &str) -> bool {
    matches!(loc, SafeResourceLocation::Resource { resource } if resource.relative_path.as_str() == rel)
}

fn has_diff(events: &[Ev], want_op: FileChangeOperation, want_rel: &str) -> bool {
    events.iter().any(|e| match e {
        Ev::Item {
            payload:
                NormalizedPayload::FileChangeDiff {
                    resource,
                    operation,
                    ..
                },
            ..
        } => *operation == want_op && has_rel(resource, want_rel),
        _ => false,
    })
}

fn assert_no_unavailable_file_locations(events: &[Ev], check_all: bool, min_diffs: usize) {
    let mut diffs = 0usize;
    for ev in events {
        if let Ev::Item { payload, .. } = ev {
            match payload {
                NormalizedPayload::ToolCall {
                    category,
                    locations,
                    ..
                } if check_all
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
                        "Unavailable on {category:?}: {locations:?}"
                    );
                }
                NormalizedPayload::FileChangeDiff { resource, .. } => {
                    diffs += 1;
                    assert!(!matches!(
                        resource,
                        SafeResourceLocation::Unavailable { .. }
                    ));
                }
                _ => {}
            }
        }
    }
    assert!(
        diffs >= min_diffs,
        "expected >= {min_diffs} diffs, saw {diffs}"
    );
}

#[test]
fn antigravity_acp_fixture_parity_contract() {
    let temp = TempDir::new();
    seed_sandbox(temp.path());
    let events = replay_fixture(
        "antigravity",
        "057a5675-b01f-4109-b884-18de917514e8",
        ANTIGRAVITY_FIXTURE,
        r"D:\SageWork\harness-parity\sandbox-antigravity",
        temp.path(),
    );
    assert_no_unavailable_file_locations(&events, true, 2);

    let plans = plan_lists(&events);
    assert!(
        plans.len() >= 2
            && plans
                .last()
                .unwrap()
                .as_slice()
                .iter()
                .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let done = completed_tools(&events);
    assert!(!done.iter().any(|(c, ..)| *c == ToolCategory::Other));
    let execs: Vec<_> = done
        .iter()
        .filter(|(c, ..)| *c == ToolCategory::Execute)
        .collect();
    assert_eq!(execs.len(), 5);
    assert!(execs.iter().all(|(_, ex, ..)| ex.exit_code == Some(0)));
    assert!(
        done.iter().any(|(c, _, locs, _)| *c == ToolCategory::Read
            && locs.iter().any(|l| has_rel(l, "sample.py")))
    );
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::Create
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::FileChange {
                operation: FileChangeOperation::Created,
                ..
            })
        )));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::WebSearch && matches!(ex.detail.as_deref(), Some(ToolDetail::WebSearch { query, .. }) if query.as_str() == "mermaid flowchart syntax")));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::Mcp && ex.mcp_server.as_deref().map(SafeText::as_str) == Some("agent-desktop") && matches!(ex.detail.as_deref(), Some(ToolDetail::Mcp { tool, .. }) if tool.as_str() == "desktop_version")));
    assert!(has_diff(&events, FileChangeOperation::Updated, "sample.py"));
    assert!(has_diff(&events, FileChangeOperation::Created, "hello.txt"));
    assert!(events.iter().any(|e| matches!(
        e,
        Ev::ChildThreadItem {
            payload: NormalizedPayload::Collaboration { .. },
            ..
        }
    )));
}

#[test]
fn opencode_acp_fixture_parity_and_edge_contracts() {
    let temp = TempDir::new();
    seed_sandbox(temp.path());
    let events = replay_fixture(
        "opencode",
        "ses_d8bcfdd67ffeYc03HRez2nP0Eq",
        OPENCODE_FIXTURE,
        r"D:\SageWork\harness-parity\sandbox-opencode",
        temp.path(),
    );
    assert_no_unavailable_file_locations(&events, false, 2);

    let plans = plan_lists(&events);
    assert_eq!((plans.len(), plans[0].as_slice().len()), (2, 3));
    assert!(
        plans[1]
            .as_slice()
            .iter()
            .all(|e| e.state == NormalizedPlanState::Completed)
    );

    let done = completed_tools(&events);
    assert!(
        !done
            .iter()
            .any(|(c, ..)| matches!(*c, ToolCategory::Other | ToolCategory::Think))
    );
    let bash: Vec<_> = done
        .iter()
        .filter(|(c, ..)| *c == ToolCategory::Execute)
        .collect();
    assert_eq!(bash.len(), 4);
    assert!(bash.iter().all(|(_, ex, ..)| ex.exit_code == Some(0)));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::Read
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::Read {
                line_start: Some(1),
                line_end: Some(10)
            })
        )));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::Search
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::Search {
                match_count: Some(1),
                ..
            })
        )));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::Create
        && matches!(
            ex.detail.as_deref(),
            Some(ToolDetail::FileChange {
                operation: FileChangeOperation::Created,
                ..
            })
        )));
    assert!(has_diff(&events, FileChangeOperation::Created, "hello.txt"));
    assert!(events.iter().any(|e| matches!(e, Ev::FilePair { old_text, new_text, .. } if old_text.is_empty() && new_text == "Hello, world!\n")));
    assert!(done.iter().any(|(c, ex, ..)| *c == ToolCategory::WebSearch && matches!(ex.detail.as_deref(), Some(ToolDetail::WebSearch { sources, .. }) if sources.as_slice().first().is_some_and(|s| s.domain.as_str() == "mermaid.js.org"))));
    assert!(done.iter().any(|(c, ex, _, out)| *c == ToolCategory::Fetch && out.is_some_and(|s| s.contains("Example Domain")) && matches!(ex.detail.as_deref(), Some(ToolDetail::WebFetch { url, content_type: Some(ct), .. }) if url.as_str() == "https://example.com" && ct.as_str().contains("text/html"))));
    assert!(events.iter().any(|e| matches!(e, Ev::ChildThreadItem { payload: NormalizedPayload::Collaboration { model: Some(m), .. }, .. } if m.as_str() == "big-pickle")));
    assert!(events.iter().any(|e| matches!(e, Ev::ChildLiveItem { role: Some(ChildTextRole::Assistant), payload: NormalizedPayload::Text { text, .. }, .. } if text.as_str() == "# Notes")));

    // OpenCode-profile regressions: question/lsp/codesearch -> Other, unknown todowrite -> Pending, cancelled.
    let mapper = temp_mapper(temp.path());
    let mut oc = StandardAcpTranslator::new(profile_for("opencode").unwrap(), "s-oc").unwrap();
    oc.begin_prompt("p1").unwrap();
    for (id, name, raw_in) in [
        ("oc1", "codesearch", json!({"query":"fn main"})),
        ("oc2", "question", json!({})),
        ("oc3", "lsp", json!({})),
    ] {
        let evs = send_upd(
            &mut oc,
            "s-oc",
            &mapper,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"name":name,"kind":"other","status":"completed","title":name,"rawInput":raw_in}),
        );
        assert_eq!(
            completed_tools(&evs).first().map(|t| t.0),
            Some(ToolCategory::Other),
            "{name}"
        );
    }
    let todo = send_upd(
        &mut oc,
        "s-oc",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"oc-todo","title":"todowrite","kind":"other","status":"in_progress","rawInput":{"todos":[{"content":"Wait","status":"blocked"}]}}),
    );
    assert_eq!(
        plan_lists(&todo)[0].as_slice()[0].state,
        NormalizedPlanState::Pending
    );
    let cancel = send_upd(
        &mut oc,
        "s-oc",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"oc-can","title":"bash","kind":"execute","status":"cancelled"}),
    );
    assert!(cancel.iter().any(|e| matches!(
        e,
        Ev::Item {
            tool_state: Some(ToolState::Cancelled),
            ..
        }
    )));

    // Antigravity-profile regressions: ToolSearch -> Other, MCP title, multi-file diffs, move original_resources, envelope exit code.
    let mut agy = StandardAcpTranslator::new(profile_for("antigravity").unwrap(), "s-agy").unwrap();
    agy.begin_prompt("p1").unwrap();
    let ts = send_upd(
        &mut agy,
        "s-agy",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"a1","name":"ToolSearch","kind":"other","status":"completed","title":"ToolSearch","rawInput":{"query":"select:Read"}}),
    );
    assert_eq!(completed_tools(&ts)[0].0, ToolCategory::Other);
    let mcp = send_upd(
        &mut agy,
        "s-agy",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-mcp","name":"call_mcp_tool","kind":"execute","status":"completed","title":"MCP Tool desktop_version","rawInput":{"ServerName":"agent-desktop","ToolName":"desktop_version","toolSummary":"Check desktop version"}}),
    );
    assert!(
        matches!(completed_tools(&mcp)[0].1.detail.as_deref(), Some(ToolDetail::Mcp { tool, display_title: Some(dt), .. }) if tool.as_str() == "desktop_version" && dt.as_str() == "Check desktop version")
    );
    let (p1, p2) = (
        temp.path().join("sample.py").canonicalize().unwrap(),
        temp.path().join("notes.md").canonicalize().unwrap(),
    );
    let multi = send_upd(
        &mut agy,
        "s-agy",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-multi","name":"edit_file","kind":"edit","status":"completed","content":[{"type":"diff","path":p1.to_str().unwrap(),"oldText":"a\n","newText":"a\nb\nc\n"},{"type":"diff","path":p2.to_str().unwrap(),"oldText":"x\n","newText":"x\ny\n"}]}),
    );
    assert!(matches!(
        completed_tools(&multi)[0].1.detail.as_deref(),
        Some(ToolDetail::FileChange {
            additions: None,
            deletions: None,
            ..
        })
    ));
    let multi_diffs: Vec<_> = multi
        .iter()
        .filter_map(|e| match e {
            Ev::Item {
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
    let mv = send_upd(
        &mut agy,
        "s-agy",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-move","name":"move_file","kind":"move","status":"completed","locations":[{"path":p2.to_str().unwrap()}],"rawInput":{"old_path":p1.to_str().unwrap(),"new_path":p2.to_str().unwrap()}}),
    );
    let mv_done = completed_tools(&mv);
    assert!(
        mv_done[0].0 == ToolCategory::Move
            && matches!(mv_done[0].1.detail.as_deref(), Some(ToolDetail::FileChange { original_resources, .. }) if original_resources.as_slice().iter().any(|l| has_rel(l, "sample.py")))
    );
    let env_cmd = send_upd(
        &mut agy,
        "s-agy",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"a-env","name":"run_command","kind":"execute","status":"completed","title":"echo hi","rawInput":{"CommandLine":"echo hi"},"rawOutput":{"output":"Command exited with code 0.\n\nCommand output:\nhi\n"}}),
    );
    assert_eq!(completed_tools(&env_cmd)[0].1.exit_code, Some(0));
}

#[test]
fn pending_write_budget_rejection_and_eviction_release_contract() {
    let temp = TempDir::new();
    let mapper = temp_mapper(temp.path());
    let mut tr = StandardAcpTranslator::new(profile_for("opencode").unwrap(), "s-b").unwrap();
    tr.begin_prompt("p-b").unwrap();
    let big = "x".repeat(220 * 1024);

    for i in 0..4 {
        let (id, req, p) = (
            format!("w-{i}"),
            format!("perm-{i}"),
            temp.path().join(format!("hold-{i}.txt")),
        );
        send_upd(
            &mut tr,
            "s-b",
            &mapper,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"title":"write","kind":"edit","status":"in_progress","rawInput":{"filePath":p.to_str().unwrap(),"content":big}}),
        );
        tr.translate_permission_request_value(json!({"id":req,"method":"session/request_permission","params":{"sessionId":"s-b","toolCall":{"toolCallId":id,"title":"write","kind":"edit"},"options":[{"optionId":"deny","name":"Deny","kind":"reject_once"}]}})).unwrap();
        tr.permission_decline_committed(&req).unwrap();
    }

    let rej = temp.path().join("rejected.txt");
    fs::write(&rej, "tiny").unwrap();
    send_upd(
        &mut tr,
        "s-b",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"w-rej","title":"write","kind":"edit","status":"in_progress","rawInput":{"filePath":rej.to_str().unwrap(),"content":big}}),
    );
    send_upd(
        &mut tr,
        "s-b",
        &mapper,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"w-rej","status":"in_progress","rawInput":{"filePath":rej.to_str().unwrap(),"content":"tiny"}}),
    );
    let rej_done = send_upd(
        &mut tr,
        "s-b",
        &mapper,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"w-rej","status":"completed","rawOutput":{"metadata":{"exists":false}}}),
    );
    assert!(!rej_done.iter().any(|e| matches!(
        e,
        Ev::Item {
            payload: NormalizedPayload::FileChangeDiff { .. },
            ..
        }
    )));

    for i in 0..512 {
        send_upd(
            &mut tr,
            "s-b",
            &mapper,
            json!({"sessionUpdate":"tool_call","toolCallId":format!("f-{i}"),"title":"read","kind":"read","status":"completed"}),
        );
    }
    let ok = temp.path().join("after-evict.txt");
    fs::write(&ok, &big).unwrap();
    send_upd(
        &mut tr,
        "s-b",
        &mapper,
        json!({"sessionUpdate":"tool_call","toolCallId":"w-ok","title":"write","kind":"edit","status":"in_progress","rawInput":{"filePath":ok.to_str().unwrap(),"content":big}}),
    );
    let ok_done = send_upd(
        &mut tr,
        "s-b",
        &mapper,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"w-ok","status":"completed","rawOutput":{"metadata":{"exists":false}}}),
    );
    assert!(has_diff(
        &ok_done,
        FileChangeOperation::Created,
        "after-evict.txt"
    ));
    assert!(
        !sage_binding_acp::profile_for("antigravity")
            .expect("antigravity profile")
            .accept_session_info_title,
        "W56: Antigravity must not overwrite user-prompt titles with session_info_update"
    );
    assert!(
        sage_binding_acp::profile_for("opencode")
            .expect("opencode profile")
            .accept_session_info_title
    );
}
