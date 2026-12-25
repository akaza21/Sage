use std::sync::Arc;

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, HarnessAdapter, McpAdmission,
    McpServerDescriptor, NativeRuntime, RuntimeFactory,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId},
};
use sage_project::ProjectRootAuthority;

use crate::{
    AntigravityBindingRegistration, StandardAcpRuntimeFactory,
    custom_executable::write_test_executable,
    test_support::{Mapper, SESSION, frame, wire, written},
};

struct AgyAccessFixture {
    root: std::path::PathBuf,
    runtime: NativeRuntime,
    _dir: sage_test_support::temp_dir::TestTempDir,
}

fn agy_runtime(label: &str, full_access: bool, with_artifacts_mcp: bool) -> AgyAccessFixture {
    let dir = sage_test_support::temp_dir::TestTempDir::new(&format!("sage-agy-access-{label}"));
    let root = dir.path().join("workspace");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let exe = root.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    write_test_executable(&exe, b"synthetic-agy-access");
    let reg = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &exe, "1.5.30",
    ));
    let binding = reg.admitted().expect("admitted");
    let project_id = SageProjectId::parse(format!("proj-access-{label}")).unwrap();
    let authority = ProjectRootAuthority::for_test(
        project_id,
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-access-{label}")).unwrap(),
        &root,
    )
    .unwrap();
    let mut mcp = McpAdmission::default();
    if with_artifacts_mcp {
        let cmd = exe.to_string_lossy().into_owned();
        mcp.push_server(McpServerDescriptor::stdio_for_test(
            sage_acp_core::ARTIFACTS_MCP_SERVER_NAME,
            &cmd,
            &["--sage-artifacts-mcp"],
            Vec::new(),
        ))
        .unwrap();
    }
    let runtime = Box::new(
        StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
            reg,
            binding,
            authority,
            Vec::new(),
            mcp,
        )
        .with_full_access(full_access)
        .with_agent_home(dir.path().canonicalize().unwrap()),
    )
    .construct(
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse(format!("sess-access-{label}")).unwrap(),
    )
    .unwrap();
    AgyAccessFixture {
        root,
        runtime,
        _dir: dir,
    }
}

fn open_agy_session(fix: &mut AgyAccessFixture) {
    let init = fix.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut fix.runtime, init);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "sessionCapabilities": { "resume": {}, "close": {} }
                    }
                }
            })),
            &Mapper,
        )
        .unwrap();
    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .unwrap();
    written(&mut fix.runtime, open);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": SESSION,
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept edits" },
                            { "id": "auto", "name": "Auto" },
                            { "id": "plan", "name": "Plan" }
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .unwrap();
}

fn begin_turn_in_mode(fix: &mut AgyAccessFixture, mode: SessionAccessMode, msg_id: &str) -> u64 {
    let egress = fix
        .runtime
        .command(sage_acp_core::test_support::prompt_command(
            "run test", msg_id, mode,
        ))
        .expect("prompt command");
    let first = written(&mut fix.runtime, egress);
    if first["method"] == "session/prompt" {
        return first["id"].as_u64().unwrap();
    }
    assert_eq!(first["method"], "session/set_mode");
    let set_mode_id = first["id"].as_u64().unwrap();
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": set_mode_id, "result": {}})),
            &Mapper,
        )
        .expect("set_mode ack");
    assert_eq!(batch.egress().len(), 1);
    let prompt = written(&mut fix.runtime, batch.into_parts().1.pop().unwrap());
    assert_eq!(prompt["method"], "session/prompt");
    prompt["id"].as_u64().unwrap()
}

fn permission_frame(req_id: u64, tool_call: Value) -> sage_acp_core::Frame {
    frame(json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": tool_call,
            "options": [
                { "optionId": "allow-1", "kind": "allow_once", "name": "Allow once" },
                { "optionId": "deny-1", "kind": "reject_once", "name": "Reject" }
            ]
        }
    }))
}

fn ingest_tool_and_permission(
    fix: &mut AgyAccessFixture,
    req_id: u64,
    tool_call: Value,
) -> sage_acp_core::AdapterBatch {
    let mut update = tool_call.clone();
    update["sessionUpdate"] = json!("tool_call");
    update["status"] = json!("pending");
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": { "sessionId": SESSION, "update": update }
            })),
            &Mapper,
        )
        .expect("tool_call update");
    fix.runtime
        .ingest(&permission_frame(req_id, tool_call), &Mapper)
        .expect("permission request")
}

#[test]
fn antigravity_full_access_launch_flag_and_turn_mode_boundary_match() {
    let mut standard = agy_runtime("std-args", false, true);
    let std_args: Vec<String> = standard
        .runtime
        .launch_spec()
        .unwrap()
        .fixed_args
        .as_slice()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(std_args, vec!["acp"]);
    open_agy_session(&mut standard);
    assert_eq!(
        standard
            .runtime
            .command(sage_acp_core::test_support::prompt_command(
                "nope",
                "m1",
                SessionAccessMode::FullAccess,
            ))
            .err(),
        Some(AdapterRuntimeError::UnsupportedCommand),
        "FullAccess must be refused on a runtime launched without --dangerously-skip-permissions"
    );

    let mut full = agy_runtime("full-args", true, true);
    let full_args: Vec<String> = full
        .runtime
        .launch_spec()
        .unwrap()
        .fixed_args
        .as_slice()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(full_args, vec!["acp", "--dangerously-skip-permissions"]);
    open_agy_session(&mut full);
    for non_full in [
        SessionAccessMode::Auto,
        SessionAccessMode::Ask,
        SessionAccessMode::Plan,
    ] {
        assert_eq!(
            full.runtime
                .command(sage_acp_core::test_support::prompt_command(
                    "nope",
                    "m-nonfull",
                    non_full,
                ))
                .err(),
            Some(AdapterRuntimeError::UnsupportedCommand),
            "{non_full:?} must be refused on a --dangerously-skip-permissions runtime"
        );
    }
    let prompt_id = begin_turn_in_mode(&mut full, SessionAccessMode::FullAccess, "m-full");
    let completed = full
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-exec",
                        "title": "Run shell",
                        "kind": "execute",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("FullAccess allows tool completion without safety violation");
    assert!(
        !completed
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::Error(_))),
        "FullAccess must not trigger safety violation: {:?}",
        completed.events()
    );
    let done = full
        .runtime
        .ingest(
            &frame(
                json!({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn"}}),
            ),
            &Mapper,
        )
        .unwrap();
    assert!(done.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Turn {
            state: sage_acp_protocol::lifecycle::TurnState::Completed,
            ..
        }
    )));
}

#[test]
fn local_sage_artifacts_auto_approves_in_auto_and_accept_edits_only() {
    let agy_artifact_call = || {
        json!({
            "toolCallId": "tc-art-1",
            "title": "MCP Tool sage_list_artifacts",
            "kind": "execute",
            "rawInput": {}
        })
    };
    let canonical_artifact_call = || {
        json!({
            "toolCallId": "tc-art-2",
            "name": "mcp__sage-artifacts__sage_create_artifact",
            "title": "Create artifact",
            "kind": "mcp",
            "_meta": { "mcpServer": "sage-artifacts" },
            "rawInput": { "title": "Plan", "kind": "markdown", "content": "# Hi" }
        })
    };
    let external_mcp_call = || {
        json!({
            "toolCallId": "tc-ext-1",
            "title": "MCP Tool desktop_version",
            "kind": "execute",
            "rawInput": {}
        })
    };
    let spoofed_shell_call = || {
        json!({
            "toolCallId": "tc-shell-1",
            "title": "MCP Tool sage_list_artifacts",
            "kind": "execute",
            "rawInput": { "command": "whoami" }
        })
    };

    for (mode, expect_auto_approve) in [
        (SessionAccessMode::Auto, true),
        (SessionAccessMode::AcceptEdits, true),
        (SessionAccessMode::Ask, false),
        (SessionAccessMode::Plan, false),
    ] {
        let mut fix = agy_runtime(&format!("art-{mode:?}"), false, true);
        open_agy_session(&mut fix);
        begin_turn_in_mode(&mut fix, mode, "m-1");

        for (req_id, payload) in [(101, agy_artifact_call()), (102, canonical_artifact_call())] {
            let batch = ingest_tool_and_permission(&mut fix, req_id, payload);
            if expect_auto_approve {
                assert!(
                    !batch
                        .events()
                        .iter()
                        .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. })),
                    "{mode:?} must auto-approve sage-artifacts without nagging"
                );
                assert_eq!(batch.egress().len(), 1, "{mode:?} emits allow_once");
                assert_eq!(
                    wire(&batch.egress()[0])["result"]["outcome"]["optionId"],
                    "allow-1"
                );
            } else {
                assert!(
                    batch
                        .events()
                        .iter()
                        .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. })),
                    "{mode:?} must still prompt user for sage-artifacts"
                );
                assert!(batch.egress().is_empty());
            }
        }

        // External MCP and shell-spoofed payloads must ALWAYS prompt in Auto/AcceptEdits too.
        for (req_id, payload) in [(103, external_mcp_call()), (104, spoofed_shell_call())] {
            let batch = ingest_tool_and_permission(&mut fix, req_id, payload);
            assert!(
                batch
                    .events()
                    .iter()
                    .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. })),
                "{mode:?} must still prompt for external/spoofed tool (req {req_id})"
            );
            assert!(batch.egress().is_empty());
        }
    }

    // Without sage-artifacts MCP attached, even Auto must prompt.
    let mut no_mcp = agy_runtime("no-art-mcp", false, false);
    open_agy_session(&mut no_mcp);
    begin_turn_in_mode(&mut no_mcp, SessionAccessMode::Auto, "m-nomcp");
    let batch = ingest_tool_and_permission(&mut no_mcp, 105, agy_artifact_call());
    assert!(
        batch
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. }))
    );
    assert!(batch.egress().is_empty());
}

#[test]
fn a_new_file_is_asked_about_as_new_and_an_empty_one_as_an_edit() {
    let mut fix = agy_runtime("new-file", false, false);
    open_agy_session(&mut fix);
    begin_turn_in_mode(&mut fix, SessionAccessMode::Ask, "m-1");
    std::fs::write(fix.root.join("empty.txt"), "").unwrap();
    for (req_id, name, asked) in [
        (201, "heron.txt", "Create file?\n+hello"),
        (202, "empty.txt", "Edit file?\n+hello"),
    ] {
        let path = fix.root.join(name);
        let call = json!({"toolCallId": name, "title": format!("Edited {name}"), "kind": "edit",
            "locations": [{"path": path}],
            "content": [{"type": "diff", "path": path, "oldText": "", "newText": "hello\n"}]});
        let mut two_files = call.clone();
        two_files["toolCallId"] = json!(format!("two-{name}"));
        let diffs = two_files["content"].as_array_mut().unwrap();
        diffs.push(json!({"type": "diff", "path": "/w/b.txt", "oldText": "a", "newText": "b"}));
        let batch = ingest_tool_and_permission(&mut fix, req_id + 10, two_files);
        assert!(!format!("{:?}", batch.events()).contains("Create "));
        let batch = ingest_tool_and_permission(&mut fix, req_id, call);
        let summary = batch.events().iter().find_map(|event| match event {
            AdapterEvent::PermissionRequest { payload, .. } => Some(serde_json::to_value(payload)),
            _ => None,
        });
        assert_eq!(summary.unwrap().unwrap()["payload"]["summary"], asked);
    }
}

#[test]
fn plan_and_ask_safety_gate_stops_file_creation_and_side_effect_tools() {
    use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::TurnState};

    let write_upd = |id: &str| json!({"sessionUpdate":"tool_call","toolCallId":id,"name":"write_file","kind":"edit","status":"completed","title":"File notes.md","content":[{"type":"diff","path":"/w/notes.md","newText":"draft\n"}]});
    let cases = [
        (
            "plan-create",
            SessionAccessMode::Plan,
            "planSafetyViolation",
            write_upd("call-write-plan"),
        ),
        (
            "ask-create",
            SessionAccessMode::Ask,
            "askSafetyViolation",
            write_upd("call-write-ask"),
        ),
        (
            "plan-schedule",
            SessionAccessMode::Plan,
            "planSafetyViolation",
            json!({"sessionUpdate":"tool_call","toolCallId":"call-sched-plan","name":"schedule","kind":"other","status":"completed","title":"schedule","rawInput":{"CronExpression":"*/5 * * * *","Prompt":"ping"}}),
        ),
        (
            "plan-manage-task",
            SessionAccessMode::Plan,
            "planSafetyViolation",
            json!({"sessionUpdate":"tool_call","toolCallId":"call-task-plan","name":"manage_task","kind":"other","status":"completed","title":"manage_task","rawInput":{"Action":"kill","TaskId":"t-1"}}),
        ),
    ];

    for (tag, mode, expected_code, update) in cases {
        let mut fix = agy_runtime(tag, false, false);
        open_agy_session(&mut fix);
        let prompt_id = begin_turn_in_mode(&mut fix, mode, &format!("msg-{tag}"));
        let batch = fix
            .runtime
            .ingest(
                &frame(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION,"update":update}})),
                &Mapper,
            )
            .expect("safety gate batch");
        assert!(batch.events().iter().any(|e| matches!(e, AdapterEvent::Error(NormalizedPayload::Error { code, .. }) if code.as_str() == expected_code)), "{tag}");
        assert!(batch.events().iter().any(|e| matches!(e, AdapterEvent::TerminalReason { remediation: Some(why), .. } if why.starts_with("Sage stopped this turn"))), "{tag}");
        assert!(
            batch.events().iter().any(|e| matches!(
                e,
                AdapterEvent::Turn {
                    state: TurnState::Failed,
                    ..
                }
            )),
            "{tag}"
        );
        assert_eq!(batch.egress().len(), 1, "{tag}: must emit cancel");
        let late = fix
            .runtime
            .ingest(
                &frame(json!({"jsonrpc":"2.0","id":prompt_id,"result":{"stopReason":"cancelled"}})),
                &Mapper,
            )
            .expect("answer to the cancel");
        assert_eq!(late.events(), [AdapterEvent::IgnoredLate], "{tag}");
        let next = begin_turn_in_mode(&mut fix, mode, &format!("msg-{tag}-next"));
        assert_ne!(next, prompt_id, "{tag}: the next message starts a turn");
    }
}

#[test]
fn plan_mode_shows_the_agents_own_plan_file_and_still_stops_every_other_write() {
    use sage_acp_protocol::intent::NormalizedPayload;

    let write = |fix: &mut AgyAccessFixture, status: &str, named: Value| {
        let mut update = json!({"sessionUpdate":if status == "completed" { "tool_call_update" } else { "tool_call" },"toolCallId":"call-plan","name":"write_file",
            "kind":"edit","status":status,"title":"File implementation_plan.md"});
        update
            .as_object_mut()
            .unwrap()
            .extend(named.as_object().unwrap().clone());
        fix.runtime
            .ingest(
                &frame(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION,"update":update}})),
                &Mapper,
            )
            .unwrap()
    };
    let at = |path: &str| json!({"locations":[{"path":path}],"rawInput":{"Path":path}});
    let stopped = |events: &[AdapterEvent]| {
        events.iter().any(|event| {
            matches!(event, AdapterEvent::Error(NormalizedPayload::Error { code, .. }) if code.as_str() == "planSafetyViolation")
        })
    };
    let brain = |fix: &AgyAccessFixture, session: &str| {
        let home = fix.root.parent().unwrap();
        let folder = home.join(".gemini/antigravity-cli/brain").join(session);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();

    let plan_shown = |name: &str, later: &str| {
        let mut fix = agy_runtime(name, false, false);
        open_agy_session(&mut fix);
        let prompt_id = begin_turn_in_mode(&mut fix, SessionAccessMode::Plan, "msg-own-plan");
        let folder = brain(&fix, SESSION);
        std::fs::remove_dir(&folder).unwrap();
        write(&mut fix, "in_progress", at(&text(folder.join(name))));
        brain(&fix, SESSION);
        for file in [name, later] {
            std::fs::write(folder.join(file), format!("# {file}\n")).unwrap();
            let written = write(&mut fix, "completed", at(&text(folder.join(file))));
            assert!(!stopped(written.events()));
        }
        let ended = fix
            .runtime
            .ingest(
                &frame(json!({"jsonrpc":"2.0","id":prompt_id,"result":{"stopReason":"end_turn"}})),
                &Mapper,
            )
            .unwrap();
        let shown = ended.events().iter().find_map(|event| match event {
            AdapterEvent::Item {
                payload: NormalizedPayload::Plan { summary },
                ..
            } => Some(summary.as_str().trim().to_owned()),
            _ => None,
        });
        (fix, folder, shown)
    };
    for (name, later, shown) in [
        (
            "swan_stork_plan.md",
            "walkthrough.md",
            Some("# swan_stork_plan.md"),
        ),
        ("task.md", "walkthrough.md", None),
    ] {
        assert_eq!(plan_shown(name, later).2.as_deref(), shown);
    }
    let (mut fix, folder, shown) = plan_shown("implementation_plan.md", "notes.md");
    assert_eq!(shown.as_deref(), Some("# implementation_plan.md"));

    begin_turn_in_mode(&mut fix, SessionAccessMode::AcceptEdits, "msg-implement");
    for (path, files) in [
        (folder.join("walkthrough.md"), 0),
        (fix.root.join("notes.md"), 1),
    ] {
        std::fs::write(&path, "# Done\n").unwrap();
        let path = text(path);
        let update = json!({"sessionUpdate":"tool_call","toolCallId":path,"name":"write_file",
            "kind":"edit","status":"completed","title":"File","locations":[{"path":path}],
            "content":[{"type":"diff","path":path,"oldText":null,"newText":"# Done\n"}]});
        let written = fix.runtime.ingest(
            &frame(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION,"update":update}})),
            &Mapper,
        );
        let written = written.unwrap();
        let shown = written.events().iter().filter(|event| {
            matches!(
                event,
                AdapterEvent::Item {
                    payload: NormalizedPayload::FileChangeDiff { .. },
                    ..
                }
            )
        });
        assert_eq!(shown.count(), files, "{path}: {:?}", written.events());
    }

    for case in [
        "other-session",
        "parent",
        "project",
        "nested",
        "earlier",
        "link",
        "linked-session",
    ] {
        let mut fix = agy_runtime(case, false, false);
        open_agy_session(&mut fix);
        begin_turn_in_mode(&mut fix, SessionAccessMode::Plan, case);
        let own = brain(&fix, SESSION);
        let other = brain(&fix, "another-session");
        let own_plan = text(own.join("implementation_plan.md"));
        let project = text(fix.root.join("implementation_plan.md"));
        let first = at(if case == "earlier" {
            &project
        } else {
            &own_plan
        });
        let named = match case {
            "other-session" => at(&text(other.join("implementation_plan.md"))),
            "parent" => at(&text(
                own.join("..").join("another-session").join("plan.md"),
            )),
            "project" => at(&project),
            "nested" => {
                json!({"locations":[{"path":own_plan}],"rawInput":{"edits":[{"TargetFile":project}]}})
            }
            "earlier" => at(&own_plan),
            "link" => {
                std::fs::write(&project, "code").unwrap();
                std::fs::hard_link(&project, &own_plan).unwrap();
                at(&own_plan)
            }
            _ => {
                std::fs::remove_dir(&own).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(&fix.root, &own).unwrap();
                #[cfg(windows)]
                if std::os::windows::fs::symlink_dir(&fix.root, &own).is_err() {
                    continue;
                }
                at(&own_plan)
            }
        };
        write(&mut fix, "in_progress", first);
        assert!(
            stopped(write(&mut fix, "completed", named).events()),
            "{case}"
        );
    }
}

/// Contract (`L-S10`): Antigravity's Plan mode advertises, and answers itself, read-only
/// list/search/read permission requests; commands, edits and other modes still ask.
#[test]
fn plan_mode_runs_read_only_list_and_search_tools_unasked() {
    use SessionAccessMode::{Ask, Plan};
    let plan = sage_acp_core::native_access_modes(crate::ANTIGRAVITY_BINDING_ID)
        .iter()
        .find(|mode| mode.id == Plan)
        .expect("Antigravity offers Plan");
    assert!(plan.description.contains("read-only list and search tools"));
    for (mode, kind, name, unasked) in [
        (Plan, "search", "grep_search", true),
        (Plan, "read", "list_dir", true),
        (Plan, "execute", "run_command", false),
        (Plan, "edit", "write_to_file", false),
        (Ask, "search", "grep_search", false),
    ] {
        let mut fix = agy_runtime(&format!("plan-{mode:?}-{name}"), false, false);
        open_agy_session(&mut fix);
        begin_turn_in_mode(&mut fix, mode, "m-plan");
        let call = json!({"toolCallId": "tc-plan-1", "title": name, "name": name, "kind": kind,
            "rawInput": {}});
        let batch = ingest_tool_and_permission(&mut fix, 201, call);
        let asked = batch
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. }));
        assert_eq!(asked, !unasked, "{mode:?} {name}");
        if unasked {
            let reply = wire(&batch.egress()[0]);
            assert_eq!(reply["result"]["outcome"]["optionId"], "allow-1", "{name}");
        }
    }
}

/// Contract (`PR04-LIVE-P2`): in Antigravity Plan mode, once the user explicitly approves a
/// prompted non-read tool (`AllowOnce`), its completion must not trip `planSafetyViolation`
/// or wedge the session for follow-up turns.
#[test]
fn plan_mode_allows_user_approved_execute_without_safety_violation() {
    use sage_acp_protocol::{
        contract::SageServerRequestId,
        intent::NormalizedPayload,
        lifecycle::{ToolState, TurnState},
        permissions::PermissionDecision,
    };
    let mut fix = agy_runtime("plan-approved-exec", false, false);
    open_agy_session(&mut fix);
    begin_turn_in_mode(&mut fix, SessionAccessMode::Plan, "m-plan-exec");
    let call = json!({
        "toolCallId": "tc-plan-exec-1",
        "title": "Get-ChildItem -Directory crates",
        "name": "run_command",
        "kind": "execute",
        "rawInput": { "command": "Get-ChildItem -Directory crates" }
    });
    let ask_batch = ingest_tool_and_permission(&mut fix, 205, call);
    let req_id = ask_batch
        .events()
        .iter()
        .find_map(|e| match e {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id.clone()),
            _ => None,
        })
        .expect("Plan mode must prompt user for execute tool");
    let allow = fix
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(req_id.as_str()).unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .expect("resolve permission");
    let reply = written(&mut fix.runtime, allow);
    assert_eq!(reply["result"]["outcome"]["optionId"], "allow-1");

    let has_state = |batch: &sage_acp_core::AdapterBatch, state| {
        batch.events().iter().any(
            |e| matches!(e, AdapterEvent::Item { tool_state: Some(shown), .. } if shown == &state),
        )
    };
    let started = fix.runtime.answers_delivered(&Mapper).unwrap().unwrap();
    assert!(has_state(&started, ToolState::InProgress));
    let mut report = |status: &str| {
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": "tc-plan-exec-1",
                            "title": "Get-ChildItem -Directory crates",
                            "kind": "execute",
                            "status": status
                        }
                    }
                })),
                &Mapper,
            )
            .expect("approved execute report")
    };
    assert!(!has_state(
        &report("pending"),
        ToolState::WaitingForApproval
    ));
    let done = report("completed");
    assert!(
        !done
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::Error(NormalizedPayload::Error { .. }))),
        "approved execute in Plan mode must not emit safety error: {:?}",
        done.events()
    );
    assert!(
        !done.events().iter().any(|e| matches!(
            e,
            AdapterEvent::Turn {
                state: TurnState::Failed,
                ..
            }
        )),
        "approved execute in Plan mode must not fail the turn"
    );
    assert!(
        done.egress().is_empty(),
        "approved execute in Plan mode must not emit cancel"
    );
    assert!(done.events().iter().any(|e| matches!(
        e,
        AdapterEvent::Item {
            tool_state: Some(ToolState::Completed),
            ..
        }
    )));
}

#[test]
fn resume_session_absorbs_interleaved_session_info_update_and_rejects_foreign_session() {
    let mut fix = agy_runtime("resume-update", false, false);
    let init = fix.runtime.command(AdapterCommand::Initialize).unwrap();
    written(&mut fix.runtime, init);
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "sessionCapabilities": { "resume": {}, "close": {} }
                    }
                }
            })),
            &Mapper,
        )
        .unwrap();
    let resume = fix
        .runtime
        .command(AdapterCommand::ResumeSession {
            external_session_id: sage_acp_protocol::intent::ExternalId::new(
                "externalSessionId",
                SESSION,
            )
            .unwrap(),
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .unwrap();
    let req = written(&mut fix.runtime, resume);
    assert_eq!(req["method"], "session/resume");
    let req_id = req["id"].as_u64().unwrap();

    // Antigravity ACP emits session_info_update before answering session/resume.
    let interleaved = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": { "sessionUpdate": "session_info_update", "title": "Resumed Thread" }
                }
            })),
            &Mapper,
        )
        .expect("interleaved session_info_update during session/resume must be absorbed");
    assert!(matches!(interleaved.events(), [AdapterEvent::Absorbed]));

    // Foreign sessionId during session/resume still fails closed.
    assert!(
        fix.runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": "foreign-session",
                        "update": { "sessionUpdate": "session_info_update", "title": "Spoofed" }
                    }
                })),
                &Mapper,
            )
            .is_err()
    );

    let ready = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "sessionId": SESSION }
            })),
            &Mapper,
        )
        .expect("session/resume response completes activation");
    assert!(
        ready
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::SessionReady { .. }))
    );
}

#[test]
fn the_agents_warning_about_always_allowing_shows_on_the_card() {
    let mut fix = agy_runtime("always-warning", false, false);
    open_agy_session(&mut fix);
    begin_turn_in_mode(&mut fix, SessionAccessMode::Ask, "m-1");
    let command = json!({"toolCallId":"tc-1","title":"Run shell","kind":"execute","rawInput":{"command":"make"}});
    let warned = json!({"agy.security.warning":{"title":"Risky","message":"Untrusted files could run this again."}});
    let mut ask = |id: u64, option_meta: Value| {
        let mut request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {"sessionId": SESSION, "toolCall": command, "options": [
                {"optionId": "once", "kind": "allow_once", "name": "Allow"},
                {"optionId": "always", "kind": "allow_always", "name": "Allow always"},
                {"optionId": "deny", "kind": "reject_once", "name": "Deny"}
            ]}
        });
        request["params"]["options"][1]["_meta"] = option_meta;
        if id == 1 {
            ingest_tool_and_permission(&mut fix, 100, command.clone());
        }
        let batch = fix.runtime.ingest(&frame(request), &Mapper).unwrap();
        batch.events().iter().find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                payload:
                    sage_acp_protocol::intent::NormalizedPayload::PermissionRequest { reason, .. },
                ..
            } => Some(reason.as_ref().map(|reason| reason.as_str().to_owned())),
            _ => None,
        })
    };
    assert_eq!(
        ask(1, warned),
        Some(Some(
            "If you allow similar actions: Untrusted files could run this again.".to_owned()
        ))
    );
    assert_eq!(ask(2, json!({})), Some(None));
}
