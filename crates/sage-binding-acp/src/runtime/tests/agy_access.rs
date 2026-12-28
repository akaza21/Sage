use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEvent, AdapterRuntimeError, HarnessAdapter, McpAdmission,
    McpServerDescriptor, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{self, AcceptEdits, Ask, Auto, FullAccess, Plan},
    contract::SageServerRequestId,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ToolState, TurnState},
    permissions::PermissionDecision,
};
use sage_test_support::temp_dir::TestTempDir;

use crate::test_support::*;

fn agy_runtime(label: &str, full_access: bool, with_artifacts_mcp: bool) -> AgyM3Fixture {
    let dir = TestTempDir::new(&format!("sage-agy-access-{label}"));
    let mut mcp = McpAdmission::default();
    if with_artifacts_mcp {
        let command = dir.path().join("sage").to_string_lossy().into_owned();
        mcp.push_server(McpServerDescriptor::stdio_for_test(
            sage_acp_core::ARTIFACTS_MCP_SERVER_NAME,
            &command,
            &["--sage-artifacts-mcp"],
            Vec::new(),
        ))
        .unwrap();
    }
    let mut fix = make_agy_fixture_with_access(label, dir.path(), mcp, full_access);
    fix._guard = Some(Box::new(dir));
    fix
}

fn agy_turn(label: &str, mode: SessionAccessMode, with_artifacts_mcp: bool) -> AgyM3Fixture {
    let mut fix = agy_runtime(label, false, with_artifacts_mcp);
    init_and_open(&mut fix, false);
    begin_turn_in_mode(&mut fix, mode);
    fix
}

fn launch_args(fix: &mut AgyM3Fixture) -> Vec<String> {
    let spec = fix.runtime.launch_spec().unwrap();
    let args = spec.fixed_args.as_slice().iter();
    args.map(|arg| arg.to_string_lossy().into_owned()).collect()
}

fn begin_turn_in_mode(fix: &mut AgyM3Fixture, mode: SessionAccessMode) -> u64 {
    let egress = fix
        .runtime
        .command(prompt_command("run test", "m-1", mode))
        .expect("prompt command");
    let first = written(&mut fix.runtime, egress);
    if first["method"] == "session/prompt" {
        return first["id"].as_u64().unwrap();
    }
    assert_eq!(first["method"], "session/set_mode");
    let batch = ingest(
        &mut fix.runtime,
        json!({"jsonrpc": "2.0", "id": first["id"], "result": {}}),
    );
    assert_eq!(batch.egress().len(), 1);
    let prompt = written(&mut fix.runtime, batch.into_parts().1.pop().unwrap());
    assert_eq!(prompt["method"], "session/prompt");
    prompt["id"].as_u64().unwrap()
}

fn ingest_tool_and_permission(fix: &mut AgyM3Fixture, id: u64, tool_call: &Value) -> AdapterBatch {
    let mut update = tool_call.clone();
    update["sessionUpdate"] = json!("tool_call");
    update["status"] = json!("pending");
    session_update(&mut fix.runtime, update);
    let options = json!([
        {"optionId": "allow-1", "kind": "allow_once", "name": "Allow once"},
        {"optionId": "deny-1", "kind": "reject_once", "name": "Reject"}
    ]);
    ingest(
        &mut fix.runtime,
        permission_request(id, tool_call.clone(), options),
    )
}

fn assert_answered_unasked(batch: &AdapterBatch, unasked: bool, case: &str) {
    assert_eq!(has_card(batch), !unasked, "{case}");
    assert_eq!(batch.egress().len(), usize::from(unasked), "{case}");
    if unasked {
        let reply = wire(&batch.egress()[0]);
        assert_eq!(reply["result"]["outcome"]["optionId"], "allow-1", "{case}");
    }
}

#[test]
fn antigravity_full_access_launch_flag_and_turn_mode_boundary_match() {
    for (full_access, args, refused) in [
        (false, vec!["acp"], vec![FullAccess]),
        (
            true,
            vec!["acp", "--dangerously-skip-permissions"],
            vec![Auto, Ask, Plan],
        ),
    ] {
        let mut fix = agy_runtime(&format!("full-{full_access}"), full_access, true);
        assert_eq!(launch_args(&mut fix), args);
        init_and_open(&mut fix, false);
        for mode in refused {
            assert_eq!(
                fix.runtime
                    .command(prompt_command("nope", "m-0", mode))
                    .err(),
                Some(AdapterRuntimeError::UnsupportedCommand),
                "{mode:?} on a runtime launched with full access {full_access}"
            );
        }
        if full_access {
            let prompt = begin_turn_in_mode(&mut fix, FullAccess);
            let completed = session_update(
                &mut fix.runtime,
                json!({"sessionUpdate": "tool_call", "toolCallId": "tc-exec",
                    "title": "Run shell", "kind": "execute", "status": "completed"}),
            );
            assert!(
                !has_error(completed.events(), None),
                "{:?}",
                completed.events()
            );
            let done = ingest(
                &mut fix.runtime,
                json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "end_turn"}}),
            );
            assert!(has_turn(done.events(), TurnState::Completed));
        }
    }
}

#[test]
fn local_sage_artifacts_auto_approves_in_auto_and_accept_edits_only() {
    let listed = json!({"toolCallId": "tc-art-1", "title": "MCP Tool sage_list_artifacts",
        "kind": "execute", "rawInput": {}});
    let created = json!({"toolCallId": "tc-art-2", "title": "Create artifact", "kind": "mcp",
        "name": "mcp__sage-artifacts__sage_create_artifact",
        "_meta": {"mcpServer": "sage-artifacts"}, "rawInput": {"title": "Plan"}});
    let external = json!({"toolCallId": "tc-ext", "title": "MCP Tool desktop_version",
        "kind": "execute", "rawInput": {}});
    let spoofed_shell = json!({"toolCallId": "tc-shell", "title": "MCP Tool sage_list_artifacts",
        "kind": "execute", "rawInput": {"command": "whoami"}});

    for (mode, attached, unasked) in [
        (Auto, true, true),
        (AcceptEdits, true, true),
        (Ask, true, false),
        (Plan, true, false),
        (Auto, false, false),
    ] {
        let mut fix = agy_turn(&format!("art-{mode:?}-{attached}"), mode, attached);
        for (id, call, unasked) in [
            (101, &listed, unasked),
            (102, &created, unasked),
            (103, &external, false),
            (104, &spoofed_shell, false),
        ] {
            let batch = ingest_tool_and_permission(&mut fix, id, call);
            assert_answered_unasked(&batch, unasked, &format!("{mode:?} {attached} {call}"));
        }
    }
}

#[test]
fn a_question_about_a_file_names_it_and_says_whether_it_is_new() {
    let mut fix = agy_turn("new-file", Ask, false);
    std::fs::write(fix.root.join("empty.txt"), "").unwrap();
    let in_project = |name: &str| fix.root.join(name).to_str().unwrap().to_owned();
    let (new, empty) = (in_project("heron.txt"), in_project("empty.txt"));
    for (req_id, name, path, asked) in [
        (201, "heron.txt", new.as_str(), "Create heron.txt?\n+hello"),
        (202, "empty.txt", &empty, "Edit empty.txt?\n+hello"),
        (203, "../a.txt", "/w/../a.txt", "Create [redacted]?\n+hello"),
        (204, "/w/a.txt", "/w/a.txt", "Create /w/a.txt?\n+hello"),
    ] {
        let call = json!({"toolCallId": name, "title": format!("Edited {name}"), "kind": "edit",
            "locations": [{"path": path}],
            "content": [{"type": "diff", "path": path, "oldText": "", "newText": "hello\n"}]});
        let mut two_files = call.clone();
        two_files["toolCallId"] = json!(format!("two-{name}"));
        let diffs = two_files["content"].as_array_mut().unwrap();
        diffs.push(json!({"type": "diff", "path": "/w/b.txt", "oldText": "a", "newText": "b"}));
        let batch = ingest_tool_and_permission(&mut fix, req_id + 10, &two_files);
        assert!(!format!("{:?}", batch.events()).contains("Create "));
        let batch = ingest_tool_and_permission(&mut fix, req_id, &call);
        let summary = batch.events().iter().find_map(|event| match event {
            AdapterEvent::PermissionRequest { payload, .. } => Some(serde_json::to_value(payload)),
            _ => None,
        });
        assert_eq!(summary.unwrap().unwrap()["payload"]["summary"], asked);
    }
}

#[test]
fn plan_and_ask_safety_gate_stops_file_creation_and_side_effect_tools() {
    let write = json!({"name": "write_file", "kind": "edit", "title": "File notes.md",
        "content": [{"type": "diff", "path": "/w/notes.md", "newText": "draft\n"}]});
    let schedule = json!({"name": "schedule", "kind": "other", "title": "schedule",
        "rawInput": {"CronExpression": "*/5 * * * *", "Prompt": "ping"}});
    let kill_task = json!({"name": "manage_task", "kind": "other", "title": "manage_task",
        "rawInput": {"Action": "kill", "TaskId": "t-1"}});
    for (case, mode, code, mut update) in [
        ("plan-create", Plan, "planSafetyViolation", write.clone()),
        ("ask-create", Ask, "askSafetyViolation", write),
        ("plan-schedule", Plan, "planSafetyViolation", schedule),
        ("plan-task", Plan, "planSafetyViolation", kill_task),
    ] {
        let mut fix = agy_runtime(case, false, false);
        init_and_open(&mut fix, false);
        let prompt_id = begin_turn_in_mode(&mut fix, mode);
        update["sessionUpdate"] = json!("tool_call");
        update["toolCallId"] = json!("call-1");
        update["status"] = json!("completed");
        let batch = session_update(&mut fix.runtime, update);
        assert!(has_error(batch.events(), Some(code)), "{case}");
        assert!(has_turn(batch.events(), TurnState::Failed), "{case}");
        let says_why = |event: &AdapterEvent| matches!(event, AdapterEvent::TerminalReason { remediation: Some(why), .. } if why.starts_with("Sage stopped this turn"));
        assert!(batch.events().iter().any(says_why), "{case}");
        assert_eq!(batch.egress().len(), 1, "{case}: must emit cancel");
        let late = ingest(
            &mut fix.runtime,
            json!({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "cancelled"}}),
        );
        assert_eq!(late.events(), [AdapterEvent::IgnoredLate], "{case}");
        let next = begin_turn_in_mode(&mut fix, mode);
        assert_ne!(next, prompt_id, "{case}: the next message starts a turn");
    }
}

#[test]
fn plan_mode_shows_the_agents_own_plan_file_and_still_stops_every_other_write() {
    let write = |fix: &mut AgyM3Fixture, status: &str, named: Value| {
        let kind = if status == "completed" {
            "tool_call_update"
        } else {
            "tool_call"
        };
        let mut update = json!({"sessionUpdate": kind, "toolCallId": "call-plan",
            "name": "write_file", "kind": "edit", "status": status,
            "title": "File implementation_plan.md"});
        let named = named.as_object().unwrap().clone();
        update.as_object_mut().unwrap().extend(named);
        session_update(&mut fix.runtime, update)
    };
    let at = |path: &str| json!({"locations":[{"path":path}],"rawInput":{"Path":path}});
    let stopped = |batch: AdapterBatch| has_error(batch.events(), Some("planSafetyViolation"));
    let brain = |fix: &AgyM3Fixture, session: &str| {
        let home = fix.root.parent().unwrap();
        let folder = home.join(".gemini/antigravity-cli/brain").join(session);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();

    let plan_shown = |name: &str, later: &str| {
        let mut fix = agy_runtime(name, false, false);
        init_and_open(&mut fix, false);
        let prompt_id = begin_turn_in_mode(&mut fix, Plan);
        let folder = brain(&fix, SESSION);
        std::fs::remove_dir(&folder).unwrap();
        write(&mut fix, "in_progress", at(&text(folder.join(name))));
        brain(&fix, SESSION);
        for file in [name, later] {
            std::fs::write(folder.join(file), format!("# {file}\n")).unwrap();
            let written = write(&mut fix, "completed", at(&text(folder.join(file))));
            assert!(!stopped(written), "{file}");
        }
        let ended = ingest(
            &mut fix.runtime,
            json!({"jsonrpc": "2.0", "id": prompt_id, "result": {"stopReason": "end_turn"}}),
        );
        let shown = ended.events().iter().find_map(|event| match event {
            AdapterEvent::Item {
                payload: NormalizedPayload::Plan { summary },
                ..
            } => Some(summary.as_str().trim().to_owned()),
            _ => None,
        });
        (fix, folder, shown)
    };
    let named = plan_shown("swan_stork_plan.md", "walkthrough.md").2;
    assert_eq!(named.as_deref(), Some("# swan_stork_plan.md"));
    assert_eq!(plan_shown("task.md", "walkthrough.md").2, None);
    let (mut fix, folder, shown) = plan_shown("implementation_plan.md", "notes.md");
    assert_eq!(shown.as_deref(), Some("# implementation_plan.md"));

    begin_turn_in_mode(&mut fix, AcceptEdits);
    for (path, files) in [
        (folder.join("walkthrough.md"), 0),
        (fix.root.join("notes.md"), 1),
    ] {
        std::fs::write(&path, "# Done\n").unwrap();
        let path = text(path);
        let update = json!({"sessionUpdate":"tool_call","toolCallId":path,"name":"write_file",
            "kind":"edit","status":"completed","title":"File","locations":[{"path":path}],
            "content":[{"type":"diff","path":path,"oldText":null,"newText":"# Done\n"}]});
        let written = session_update(&mut fix.runtime, update);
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
        let mut fix = agy_turn(case, Plan, false);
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
        assert!(stopped(write(&mut fix, "completed", named)), "{case}");
    }
}

/// Contract (`L-S10`): Antigravity's Plan mode answers read-only list/search/read permission
/// requests itself; commands, edits and other modes still ask.
#[test]
fn plan_mode_runs_read_only_list_and_search_tools_unasked() {
    for (mode, kind, name, unasked) in [
        (Plan, "search", "grep_search", true),
        (Plan, "read", "list_dir", true),
        (Plan, "execute", "run_command", false),
        (Plan, "edit", "write_to_file", false),
        (Ask, "search", "grep_search", false),
    ] {
        let mut fix = agy_turn(&format!("plan-{mode:?}-{name}"), mode, false);
        let call = json!({"toolCallId": "tc-plan-1", "title": name, "name": name, "kind": kind,
            "rawInput": {}});
        let batch = ingest_tool_and_permission(&mut fix, 100, &call);
        assert_answered_unasked(&batch, unasked, &format!("{mode:?} {name}"));
    }
}

/// Contract (`PR04-LIVE-P2`): in Antigravity Plan mode, once the user explicitly approves a
/// prompted non-read tool (`AllowOnce`), its completion must not trip `planSafetyViolation`
/// or wedge the session for follow-up turns.
#[test]
fn plan_mode_allows_user_approved_execute_without_safety_violation() {
    let mut fix = agy_turn("plan-approved-exec", Plan, false);
    let title = "Get-ChildItem -Directory crates";
    let call = json!({"toolCallId": "tc-exec", "title": title, "name": "run_command",
        "kind": "execute", "rawInput": {"command": title}});
    let asked = ingest_tool_and_permission(&mut fix, 100, &call);
    let request = asked
        .events()
        .iter()
        .find_map(|event| match event {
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
            request_id: SageServerRequestId::parse(request.as_str()).unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .expect("resolve permission");
    let reply = written(&mut fix.runtime, allow);
    assert_eq!(reply["result"]["outcome"]["optionId"], "allow-1");

    let started = fix.runtime.answers_delivered(&Mapper).unwrap().unwrap();
    assert!(has_tool_state(started.events(), ToolState::InProgress));
    let mut report = |status: &str| {
        session_update(
            &mut fix.runtime,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "tc-exec",
                "title": title, "kind": "execute", "status": status}),
        )
    };
    let pending = report("pending");
    assert!(!has_tool_state(
        pending.events(),
        ToolState::WaitingForApproval
    ));
    let done = report("completed");
    assert!(has_tool_state(done.events(), ToolState::Completed));
    assert!(!has_error(done.events(), None), "{:?}", done.events());
    assert!(!has_turn(done.events(), TurnState::Failed));
    assert!(done.egress().is_empty(), "must not emit cancel");
}

#[test]
fn resume_session_absorbs_interleaved_session_info_update_and_rejects_foreign_session() {
    let mut fix = agy_runtime("resume-update", false, false);
    initialize_agy(&mut fix, false);
    let resume = fix
        .runtime
        .command(AdapterCommand::ResumeSession {
            external_session_id: ExternalId::new("externalSessionId", SESSION).unwrap(),
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .unwrap();
    let request = written(&mut fix.runtime, resume);
    assert_eq!(request["method"], "session/resume");

    let info = |session: &str| {
        frame(
            json!({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": session,
                "update": {"sessionUpdate": "session_info_update", "title": "Resumed Thread"}
            }}),
        )
    };
    let interleaved = fix
        .runtime
        .ingest(&info(SESSION), &Mapper)
        .expect("session_info_update before the session/resume answer must be absorbed");
    assert!(matches!(interleaved.events(), [AdapterEvent::Absorbed]));
    assert!(
        fix.runtime
            .ingest(&info("foreign-session"), &Mapper)
            .is_err()
    );

    let ready = ingest(
        &mut fix.runtime,
        json!({"jsonrpc": "2.0", "id": request["id"], "result": {"sessionId": SESSION}}),
    );
    assert!(
        ready
            .events()
            .iter()
            .any(|e| matches!(e, AdapterEvent::SessionReady { .. }))
    );
}

#[test]
fn the_agents_warning_about_always_allowing_shows_on_the_card() {
    let mut fix = agy_turn("always-warning", Ask, false);
    let command = json!({"toolCallId": "tc-1", "title": "Run shell", "kind": "execute",
        "rawInput": {"command": "make"}});
    ingest_tool_and_permission(&mut fix, 100, &command);
    let mut reason = |id: u64, option_meta: Value| {
        let options = json!([
            {"optionId": "once", "kind": "allow_once", "name": "Allow"},
            {"optionId": "always", "kind": "allow_always", "name": "Always", "_meta": option_meta}
        ]);
        let batch = ingest(
            &mut fix.runtime,
            permission_request(id, command.clone(), options),
        );
        let [AdapterEvent::PermissionRequest { payload, .. }] = batch.events() else {
            panic!("one permission card, got {:?}", batch.events());
        };
        serde_json::to_value(payload).unwrap()["payload"]["reason"].clone()
    };
    let warning = json!({"agy.security.warning": {"title": "Risky",
        "message": "Untrusted files could run this again."}});
    assert_eq!(
        reason(1, warning),
        "If you allow similar actions: Untrusted files could run this again."
    );
    assert_eq!(reason(2, json!({})), Value::Null);
}
