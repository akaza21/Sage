use super::*;
use crate::bridge::Refusal;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_protocol::{access_mode::SessionAccessMode, permissions::PermissionDecision};
#[test]
fn pi_bridge_journey_asked_allowed_and_single_use_write_emits_saved_pair() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    let batch = j.prepare("write", json!({"path":"a.txt","content":"new content"}));
    assert!(matches!(
        batch.events(),
        [
            AdapterEvent::Item {
                tool_state: Some(ToolState::WaitingForApproval),
                ..
            },
            AdapterEvent::PermissionRequest { .. }
        ]
    ));
    assert!(!j.root.join("a.txt").exists());
    j.allow();
    assert!(!j.root.join("a.txt").exists());
    let batch = j.dialog("commit-1", "sage.pi.commit.v1", "tool-1");
    assert!(
        matches!(batch.events(), [AdapterEvent::Item { .. }, AdapterEvent::FilePair { old_text, new_text, .. }] if old_text.is_empty() && new_text == "new content")
    );
    assert_eq!(request(&batch.egress()[0])["value"], "written");
    assert_eq!(
        std::fs::read_to_string(j.root.join("a.txt")).unwrap(),
        "new content"
    );
    let replay = j.dialog("commit-2", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&replay.egress()[0])["value"],
        Refusal::NotApproved.message()
    );
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
}
#[test]
fn pi_bridge_300kib_edit_writes_and_degrades_to_summary_only_without_teardown() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    let big = "line-of-text-for-300kib-edit\n".repeat(11_000);
    assert!(big.len() > 262_144 && big.len() < 1_048_576);
    let batch = j.prepare("write", json!({"path":"big.txt","content": big}));
    assert!(matches!(
        batch.events(),
        [
            AdapterEvent::Item {
                tool_state: Some(ToolState::WaitingForApproval),
                ..
            },
            AdapterEvent::PermissionRequest { .. }
        ]
    ));
    j.allow();
    let batch = j.dialog("commit-big", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        batch.events().len(),
        1,
        "summary-only edit emits FileChange item without FilePair: {:?}",
        batch.events()
    );
    assert!(matches!(
        &batch.events()[0],
        AdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                truncated: true,
                pair_available: false,
                ..
            },
            ..
        }
    ));
    assert_eq!(request(&batch.egress()[0])["value"], "written");
    assert_eq!(
        std::fs::read_to_string(j.root.join("big.txt")).unwrap(),
        big
    );
}
#[test]
fn pi_bridge_journey_read_only_denies_edits_and_commands_without_side_effects() {
    for (mode, tool, args, refusal) in [
        (
            SessionAccessMode::ReadOnly,
            "write",
            json!({"path":"a.txt","content":"bad"}),
            Refusal::ReadOnly,
        ),
        (
            SessionAccessMode::ReadOnly,
            "bash",
            json!({"command":"touch a.txt"}),
            Refusal::ReadOnly,
        ),
        (
            SessionAccessMode::ReadOnly,
            "powershell",
            json!({"command":"New-Item a.txt"}),
            Refusal::ReadOnly,
        ),
    ] {
        let mut j = Journey::new(mode);
        let batch = j.prepare(tool, args);
        assert!(batch.events().is_empty());
        assert_eq!(request(&batch.egress()[0])["value"], refusal.message());
        assert!(!j.root.join("a.txt").exists());
    }
}
#[test]
fn extension_tool_approvals_work_in_both_access_modes_and_free_the_pending_slot() {
    for mode in [
        SessionAccessMode::ReadOnly,
        SessionAccessMode::WorkspaceWrite,
    ] {
        let mut j = Journey::new(mode);
        let batch = j.prepare("fixture_echo", json!({"text":"hello", "path":17}));
        let [
            AdapterEvent::PermissionRequest {
                payload:
                    NormalizedPayload::PermissionRequest {
                        category, summary, ..
                    },
                ..
            },
        ] = &batch.events()[1..]
        else {
            panic!("extension approval: {:?}", batch.events());
        };
        assert_eq!(*category, ToolCategory::Extension);
        let args = summary
            .as_str()
            .strip_prefix("Allow extension tool fixture_echo?\n")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(args).unwrap(),
            json!({"text":"hello", "path":17})
        );
        j.allow();
        assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
        let next = j.prepare_as("tool-2", "prepare-2", "another_tool", json!({}));
        assert!(matches!(
            next.events(),
            [
                AdapterEvent::Item { .. },
                AdapterEvent::PermissionRequest { .. }
            ]
        ));
        let deny = j
            .runtime
            .command(AdapterCommand::ResolvePermission {
                request_id: SageServerRequestId::parse("prepare-2").unwrap(),
                decision: PermissionDecision::DENY,
            })
            .unwrap();
        j.runtime.commit_mandatory_egress(deny.token()).unwrap();
        assert_eq!(
            deliver(&mut j.runtime, deny)["value"],
            Refusal::Denied.message()
        );
        assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    }
}
#[test]
fn extension_names_and_schemas_are_not_interpreted_as_managed_tools_and_oversize_is_refused() {
    let mut j = Journey::new(SessionAccessMode::ReadOnly);
    j.runtime
        .ingest(
            &frame(
                json!({"type":"tool_execution_start","toolCallId":"custom-write",
        "toolName":"write","args":{"path":17}}),
            ),
            &Mapper,
        )
        .unwrap();
    let batch = j.dialog(
        "custom-approval",
        "sage.pi.prepare.v1",
        &json!({
            "version":1,"toolCallId":"custom-write","tool":"write","kind":"extension",
            "label":"Custom writer","args":{"path":17}
        })
        .to_string(),
    );
    assert!(
        matches!(batch.events(), [AdapterEvent::Item { payload: NormalizedPayload::ToolCall {
        category: ToolCategory::Extension, label, .. }, .. }, AdapterEvent::PermissionRequest {
        payload: NormalizedPayload::PermissionRequest { category: ToolCategory::Extension, summary, .. }, ..
    }] if label.as_str() == "Custom writer" && summary.as_str() == "Allow extension tool write (Custom writer)?\n{\"path\":17}")
    );
    let allow = j
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("custom-approval").unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .unwrap();
    assert_eq!(deliver(&mut j.runtime, allow)["value"], "approved");
    let ended = j
        .runtime
        .ingest(
            &frame(json!({"type":"tool_execution_end",
                "toolCallId":"custom-write", "toolName":"write", "isError":false,
                "result":{"content":[{"type":"text","text":"Custom operation complete"}]}
            })),
            &Mapper,
        )
        .unwrap();
    assert!(
        matches!(ended.events(), [AdapterEvent::Item { payload: NormalizedPayload::ToolCall {
        category: ToolCategory::Extension, output_summary: Some(output), .. }, ..
    }] if output.as_str() == "Custom operation complete")
    );

    for bytes in [65_536, 262_144] {
        let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
        let batch = j.prepare("fixture_echo", json!({"text":"x".repeat(bytes)}));
        assert!(batch.events().is_empty());
        assert_eq!(
            request(&batch.egress()[0])["value"],
            Refusal::TooLarge.message()
        );
        assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    }
}
#[test]
fn pi_bridge_journey_conflict_and_unwritten_approval_deny_commit() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    let early = j.dialog("commit-early", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&early.egress()[0])["value"],
        Refusal::NotApproved.message()
    );
    assert!(!j.root.join("a.txt").exists());
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    j.allow();
    std::fs::write(j.root.join("a.txt"), "user").unwrap();
    let conflict = j.dialog("commit-conflict", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&conflict.egress()[0])["value"],
        Refusal::Changed.message()
    );
    assert_eq!(
        std::fs::read_to_string(j.root.join("a.txt")).unwrap(),
        "user"
    );
}
#[test]
fn pi_bridge_journey_denied_permission_and_cancel_clear_pending_bytes() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    let deny = j
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("prepare-1").unwrap(),
            decision: PermissionDecision::DENY,
        })
        .unwrap();
    j.runtime.commit_mandatory_egress(deny.token()).unwrap();
    assert_eq!(
        deliver(&mut j.runtime, deny)["value"],
        Refusal::Denied.message()
    );
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    assert!(!j.root.join("a.txt").exists());
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    j.runtime.command(AdapterCommand::Cancel).unwrap();
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
}

#[test]
fn a_written_refusal_reason_reaches_the_bridge_after_sages_fixed_lead() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    assert!(j.runtime.snapshot().permission_reject_reason);
    let card = j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    assert!(card.events().iter().any(|event| matches!(
        event,
        AdapterEvent::PermissionRequest {
            payload: sage_acp_protocol::intent::NormalizedPayload::PermissionRequest {
                accepts_deny_reason: true,
                ..
            },
            ..
        }
    )));
    let deny = j
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("prepare-1").unwrap(),
            decision: PermissionDecision::Deny(
                sage_acp_protocol::permissions::DenyReason::parse("approved").unwrap(),
            ),
        })
        .unwrap();
    j.runtime.commit_mandatory_egress(deny.token()).unwrap();

    assert_eq!(
        deliver(&mut j.runtime, deny)["value"],
        format!("{}. The user said:\napproved", Refusal::Denied.message())
    );
    assert!(!j.root.join("a.txt").exists());
    let plain = Journey::with_bridge(SessionAccessMode::WorkspaceWrite, false);
    assert!(!plain.runtime.snapshot().permission_reject_reason);
}

#[test]
fn pi_bridge_write_authority_ends_with_the_turn_that_granted_it() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    j.allow();
    j.settle();
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    let stale = j.dialog("commit-stale", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&stale.egress()[0])["value"],
        Refusal::Inactive.message()
    );

    j.turn("read-only-turn", SessionAccessMode::ReadOnly);
    let batch = j.prepare_as(
        "tool-2",
        "prepare-2",
        "write",
        json!({"path":"a.txt","content":"later"}),
    );
    assert!(batch.events().is_empty());
    assert_eq!(
        request(&batch.egress()[0])["value"],
        Refusal::ReadOnly.message()
    );
    assert!(!j.root.join("a.txt").exists());
}

#[test]
fn pi_without_admitted_bridge_refuses_write_dialogs_even_in_write_mode() {
    let mut j = Journey::with_bridge(SessionAccessMode::WorkspaceWrite, false);
    let body = json!({"version":1,"toolCallId":"tool-1","tool":"write","args":{"path":"a.txt","content":"agent"}});
    let batch = j.dialog("prepare-1", "sage.pi.prepare.v1", &body.to_string());
    assert!(batch.events().is_empty());
    assert_eq!(
        request(&batch.egress()[0])["value"],
        Refusal::Unsupported.message()
    );
    let commit = j.dialog("commit-1", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&commit.egress()[0])["value"],
        Refusal::Unsupported.message()
    );
    assert!(!j.root.join("a.txt").exists());
}

#[test]
fn pi_bridge_rejects_sensitive_and_oversized_dialog_ids() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    for id in [
        "".to_owned(),
        "x".repeat(513),
        "/private/identity".to_owned(),
    ] {
        let result = j.runtime.ingest(&frame(json!({"type":"extension_ui_request", "method":"input","id":id,"title":"sage.pi.prepare.v1","placeholder":"{}"})), &Mapper);
        assert!(result.is_err());
    }
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
}

#[test]
fn pi_bridge_refuses_protected_aliases_and_paths_the_prompt_cannot_show() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    std::fs::create_dir(j.root.join(".git")).unwrap();
    std::fs::write(j.root.join(".git").join("config"), "[core]\n").unwrap();
    let long = format!("{}.txt", "d".repeat(480));
    for (index, path) in [
        ".GIT/config",
        ".Git/hooks/pre-commit",
        "GIT~1/config",
        ".git./config",
        "NODE_M~1/pkg.js",
        "notes. ",
        "line\nbreak.txt",
        "right\u{202e}txt.exe",
        long.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        let batch = j.prepare_as(
            &format!("tool-{index}"),
            &format!("prepare-{index}"),
            "write",
            json!({"path":path,"content":"[core]\n\tfsmonitor = calc\n"}),
        );
        assert!(batch.events().is_empty(), "{path:?}");
        assert_eq!(
            request(&batch.egress()[0])["value"],
            Refusal::ProtectedPath.message(),
            "{path:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(j.root.join(".git").join("config")).unwrap(),
        "[core]\n"
    );
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
}

#[test]
fn pi_bridge_expired_prompt_is_withdrawn_durably_and_frees_the_turn() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"first"}));
    let waiting = j
        .runtime
        .ingest(
            &frame(json!({
                "type":"extension_ui_request", "method":"input", "id":"waiting", "title":"Name?"
            })),
            &Mapper,
        )
        .unwrap();
    assert!(matches!(waiting.events(), [AdapterEvent::Absorbed]));
    let withdrawn = j.dialog("withdraw-1", "sage.pi.withdraw.v1", "tool-1");
    assert!(matches!(
        withdrawn.events(),
        [AdapterEvent::PermissionResolved { external_request_id, state, .. }]
            if external_request_id.as_str() == "prepare-1"
                && *state == sage_acp_protocol::lifecycle::ServerRequestState::Cancelled
    ));
    assert_eq!(
        request(&withdrawn.egress()[0])["value"],
        Refusal::Withdrawn.message()
    );
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    assert!(j.runtime.answers_delivered(&Mapper).unwrap().is_none());
    let reply = withdrawn.into_parts().1.remove(0);
    if reply.token().is_mandatory() {
        j.runtime.commit_mandatory_egress(reply.token()).unwrap();
    }
    j.runtime
        .resolve_egress(reply.token().clone(), EgressResolution::Queued)
        .unwrap();
    assert!(j.runtime.answers_delivered(&Mapper).unwrap().is_none());
    j.runtime
        .resolve_egress(reply.into_token(), EgressResolution::Written)
        .unwrap();
    let next = j
        .runtime
        .answers_delivered(&Mapper)
        .unwrap()
        .expect("withdrawal releases the waiting question");
    assert!(
        matches!(next.events(), [AdapterEvent::PermissionRequest { external_request_id, .. }] if external_request_id.as_str() == "waiting")
    );
    let reply = j
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse("waiting").unwrap(),
            decision: PermissionDecision::Answer(
                serde_json::from_value(json!([{"questionId":"answer","text":"Ada"}])).unwrap(),
            ),
        })
        .unwrap();
    assert_eq!(
        deliver(&mut j.runtime, reply),
        json!({"type":"extension_ui_response","id":"waiting","value":"Ada"})
    );
    assert!(j.runtime.answers_delivered(&Mapper).unwrap().is_none());
    assert!(
        j.runtime
            .command(AdapterCommand::ResolvePermission {
                request_id: SageServerRequestId::parse("prepare-1").unwrap(),
                decision: PermissionDecision::AllowOnce,
            })
            .is_err()
    );
    let next = j.prepare_as(
        "tool-2",
        "prepare-2",
        "write",
        json!({"path":"a.txt","content":"second"}),
    );
    assert!(matches!(
        next.events(),
        [
            AdapterEvent::Item {
                tool_state: Some(ToolState::WaitingForApproval),
                ..
            },
            AdapterEvent::PermissionRequest { .. }
        ]
    ));
    assert!(!j.root.join("a.txt").exists());
}

#[test]
fn pi_bridge_approval_recorded_before_expiry_still_commits() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    j.prepare("write", json!({"path":"a.txt","content":"agent"}));
    j.allow();
    let settled = j.dialog("withdraw-1", "sage.pi.withdraw.v1", "tool-1");
    assert!(settled.events().is_empty());
    assert_eq!(request(&settled.egress()[0])["value"], "approved");
    let commit = j.dialog("commit-1", "sage.pi.commit.v1", "tool-1");
    assert_eq!(request(&commit.egress()[0])["value"], "written");
    assert_eq!(
        std::fs::read_to_string(j.root.join("a.txt")).unwrap(),
        "agent"
    );
}
#[test]
fn pi_bridge_journey_shell_command_asks_and_its_approval_frees_the_slot() {
    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    let batch = j.prepare("bash", json!({"command":"cargo test"}));
    let [
        AdapterEvent::Item {
            tool_state: Some(ToolState::WaitingForApproval),
            ..
        },
        AdapterEvent::PermissionRequest { payload, .. },
    ] = batch.events()
    else {
        panic!("a command did not ask: {:?}", batch.events());
    };
    let NormalizedPayload::PermissionRequest {
        category, summary, ..
    } = payload
    else {
        panic!("not a permission payload");
    };
    assert_eq!(*category, sage_acp_protocol::intent::ToolCategory::Execute);
    assert!(
        summary.as_str().ends_with("\ncargo test"),
        "{}",
        summary.as_str()
    );
    j.allow();
    let started = j.runtime.answers_delivered(&Mapper).unwrap().unwrap();
    assert!(matches!(
        started.events(),
        [AdapterEvent::Item {
            tool_state: Some(ToolState::InProgress),
            ..
        }]
    ));
    assert!(j.runtime.bridge.as_ref().unwrap().pending.is_none());
    let commit = j.dialog("commit-1", "sage.pi.commit.v1", "tool-1");
    assert_eq!(
        request(&commit.egress()[0])["value"],
        Refusal::NotApproved.message()
    );
    let replay = j.prepare_as(
        "tool-1",
        "prepare-2",
        "bash",
        json!({"command":"cargo test"}),
    );
    assert_eq!(
        request(&replay.egress()[0])["value"],
        Refusal::Replayed.message()
    );
    let next = j.prepare_as(
        "tool-2",
        "prepare-3",
        "bash",
        json!({"command":"cargo build"}),
    );
    assert!(matches!(
        next.events(),
        [
            AdapterEvent::Item {
                tool_state: Some(ToolState::WaitingForApproval),
                ..
            },
            AdapterEvent::PermissionRequest { .. }
        ]
    ));
}

#[test]
fn pi_1_5_tools_preserve_search_patterns_commands_extension_tools_and_exit_codes() {
    use sage_acp_protocol::intent::ToolCategory;

    let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
    let cases = [
        (
            "t-grep",
            "grep",
            json!({"pattern": "ToolPresentation", "path": "src"}),
            ToolCategory::Search,
            "Search ToolPresentation",
            Some("ToolPresentation"),
        ),
        (
            "t-find",
            "find",
            json!({"pattern": "*.rs", "path": "crates"}),
            ToolCategory::Search,
            "Find *.rs",
            Some("*.rs"),
        ),
        (
            "t-bash",
            "bash",
            json!({"command": "cargo test --workspace"}),
            ToolCategory::Execute,
            "cargo test --workspace",
            Some("cargo test --workspace"),
        ),
        (
            "t-code",
            "codemode",
            json!({"code": "return tools.read({ path: 'Cargo.toml' })"}),
            ToolCategory::Execute,
            "codemode: return tools.read",
            Some("tools.read"),
        ),
        (
            "t-search",
            "tool_search",
            json!({"query": "github pull requests"}),
            ToolCategory::Search,
            "Search tools: github pull requests",
            Some("github pull requests"),
        ),
        (
            "t-ask",
            "ask_question",
            json!({"question": "Proceed with deploy?"}),
            ToolCategory::Think,
            "Ask user",
            Some("Proceed with deploy?"),
        ),
        (
            "t-mcp",
            "mcp__github__list_prs",
            json!({"state": "open"}),
            ToolCategory::Mcp,
            "list_prs",
            Some("open"),
        ),
    ];

    for (id, name, args, want_cat, want_label_prefix, want_in) in cases {
        let batch = feed(
            &mut j.runtime,
            json!({"type": "tool_execution_start", "toolCallId": id, "toolName": name, "args": args}),
            name,
        );
        let (
            NormalizedPayload::ToolCall {
                category,
                label,
                input_summary,
                ..
            },
            _,
        ) = sole_item(&batch)
        else {
            panic!("expected ToolCall for {name}: {:?}", batch.events());
        };
        assert_eq!(*category, want_cat, "tool={name}");
        assert!(
            label.as_str().starts_with(want_label_prefix),
            "tool={name}: expected label starting with {want_label_prefix:?}, got {:?}",
            label.as_str()
        );
        if let Some(sub) = want_in {
            assert!(
                input_summary
                    .as_ref()
                    .is_some_and(|s| s.as_str().contains(sub)),
                "tool={name}: expected input_summary containing {sub:?}, got {input_summary:?}"
            );
        }
    }

    let ended = feed(
        &mut j.runtime,
        json!({
            "type": "tool_execution_end",
            "toolCallId": "t-bash",
            "toolName": "bash",
            "isError": true,
            "result": {
                "content": [{"type": "text", "text": "test failed"}],
                "details": {"exitCode": 101}
            }
        }),
        "bash end",
    );
    let (NormalizedPayload::ToolCall { execution, .. }, _) = sole_item(&ended) else {
        panic!("expected bash ToolCall end");
    };
    assert_eq!(execution.exit_code, Some(101));
}

/// Contracts (`L-S7`..`L-S9`): in Workspace edits a command the shared classifier proves
/// read-only is approved unasked with no card change; any other command first re-emits its row
/// as `WaitingForApproval`, then asks; a failed command keeps Pi's text-only exit code.
#[test]
fn pi_workspace_edits_runs_read_only_commands_unasked_and_gates_the_rest() {
    let gated = |batch: &AdapterBatch| {
        matches!(
            batch.events(),
            [
                AdapterEvent::Item {
                    tool_state: Some(ToolState::WaitingForApproval),
                    ..
                },
                AdapterEvent::PermissionRequest { .. }
            ]
        )
    };
    for (command, unasked) in [
        ("git status", true),
        ("rg TODO src", true),
        ("ls -la", true),
        ("cargo test", false),
        ("rm -rf target", false),
        ("ls; rm x", false),
        ("cat a.txt > b.txt", false),
    ] {
        let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
        let batch = j.prepare("bash", json!({ "command": command }));
        if unasked {
            assert!(batch.events().is_empty(), "{command}: {:?}", batch.events());
            assert_eq!(
                request(&batch.egress()[0])["value"],
                "approved",
                "{command}"
            );
        } else {
            assert!(gated(&batch), "{command}: {:?}", batch.events());
        }
    }
    use sage_acp_protocol::lifecycle::ItemLifecycle::{Completed, Failed};
    for (tool, is_error, text, expected) in [
        (
            "bash",
            true,
            "error: failed\nCommand exited with code 101\n",
            (Failed, Some(101)),
        ),
        (
            "bash",
            false,
            "log\nCommand exited with code 1",
            (Completed, None),
        ),
        (
            "read",
            true,
            "x\nCommand exited with code 7",
            (Failed, None),
        ),
        (
            "bash",
            true,
            "note: Command exited with code 9",
            (Failed, None),
        ),
    ] {
        let mut j = Journey::new(SessionAccessMode::WorkspaceWrite);
        let args = if tool == "bash" {
            json!({ "command": "cargo build" })
        } else {
            json!({ "path": "a.txt" })
        };
        if gated(&j.prepare(tool, args)) {
            j.allow();
        }
        let ended = feed(
            &mut j.runtime,
            json!({"type": "tool_execution_end", "toolCallId": "tool-1", "toolName": tool,
                "isError": is_error,
                "result": {"content": [{"type": "text", "text": text}], "details": {}}}),
            "tool end",
        );
        let (NormalizedPayload::ToolCall { execution, .. }, lifecycle) = sole_item(&ended) else {
            panic!("{text:?}: expected a ToolCall end: {:?}", ended.events());
        };
        assert_eq!((*lifecycle, execution.exit_code), expected, "{text:?}");
    }
}

#[test]
fn each_mode_asks_only_for_what_it_says() {
    use SessionAccessMode::{AcceptEdits, Ask, FullAccess};
    let write = || ("write", json!({"path":"a.txt","content":"agent"}));
    let outside = || ("write", json!({"path":"../a.txt","content":"agent"}));
    let read = || ("bash", json!({"command":"git status"}));
    let run = || {
        (
            "bash",
            json!({"command":"cat <<END > b.txt\none\u{200b}\n\ntwo\nEND"}),
        )
    };
    let extension = || ("powershell", json!({"command":"New-Item a.txt"}));
    let outside_refused = Refusal::OutsideWorkspace.message();
    let unshowable = Refusal::Undisplayable.message();
    for (mode, (tool, args), answer) in [
        (Ask, write(), None),
        (Ask, read(), None),
        (Ask, extension(), None),
        (AcceptEdits, write(), Some("approved")),
        (AcceptEdits, outside(), Some(outside_refused)),
        (AcceptEdits, read(), None),
        (AcceptEdits, run(), Some(unshowable)),
        (AcceptEdits, extension(), None),
        (FullAccess, write(), Some("approved")),
        (FullAccess, outside(), Some(outside_refused)),
        (FullAccess, run(), Some("approved")),
        (FullAccess, extension(), Some("approved")),
    ] {
        let mut j = Journey::new(mode);
        let batch = j.prepare(tool, args.clone());
        assert_eq!(
            batch.events().is_empty(),
            answer.is_some(),
            "{mode:?} {args}"
        );
        let replied = batch
            .egress()
            .first()
            .map(|egress| request(egress)["value"].clone());
        assert_eq!(replied, answer.map(Value::from), "{mode:?} {args}");
        let commit = j.dialog("commit-1", "sage.pi.commit.v1", "tool-1");
        let written = tool == "write" && answer == Some("approved");
        assert_eq!(request(&commit.egress()[0])["value"] == "written", written);
        assert_eq!(j.root.join("a.txt").exists(), written, "{mode:?} {args}");
    }
}

#[test]
fn a_long_turn_in_full_access_does_not_run_into_the_limit_for_questions() {
    let mut j = Journey::new(SessionAccessMode::FullAccess);
    for call in 0..40 {
        let (tool, id) = (format!("tool-{call}"), format!("prepare-{call}"));
        let batch = j.prepare_as(&tool, &id, "bash", json!({"command":"cargo test"}));
        assert_eq!(request(&batch.egress()[0])["value"], "approved", "{call}");
    }
}

#[test]
fn dont_ask_again_covers_only_the_same_request_in_later_turns_and_never_an_edit() {
    let mut j = Journey::new(SessionAccessMode::Ask);
    let offers_always = |batch: &AdapterBatch| {
        let Some(AdapterEvent::PermissionRequest {
            payload:
                NormalizedPayload::PermissionRequest {
                    always_allow_scopes,
                    ..
                },
            ..
        }) = batch.events().last()
        else {
            panic!("it did not ask: {:?}", batch.events());
        };
        !always_allow_scopes.as_slice().is_empty()
    };
    let answer = |j: &mut Journey, id: &str, decision| {
        j.runtime.command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(id).unwrap(),
            decision,
        })
    };
    let test = json!({"command":"cargo test"});
    assert!(offers_always(&j.prepare("bash", test.clone())));
    let scope =
        Some(sage_acp_protocol::contract::SafeText::new("alwaysScopeId", "session").unwrap());
    let allowed = answer(&mut j, "prepare-1", PermissionDecision::AllowAlways(scope)).unwrap();
    assert_eq!(deliver(&mut j.runtime, allowed)["value"], "approved");
    j.settle();

    j.turn("next-turn", SessionAccessMode::Ask);
    let same = j.prepare_as("tool-2", "prepare-2", "bash", test.clone());
    assert_eq!(request(&same.egress()[0])["value"], "approved");
    let other = json!({"command":"cargo test --all"});
    assert!(offers_always(&j.prepare_as(
        "tool-3",
        "prepare-3",
        "bash",
        other
    )));
    j.settle();

    j.turn("edit-turn", SessionAccessMode::Ask);
    let edit = json!({"path":"a.txt","content":"agent"});
    assert!(!offers_always(&j.prepare_as(
        "tool-4",
        "prepare-4",
        "write",
        edit
    )));
    assert!(answer(&mut j, "prepare-4", PermissionDecision::ALLOW_ALWAYS).is_err());
    j.settle();

    j.turn("extension-turn", SessionAccessMode::Ask);
    let echo = || json!({"text":"hello"});
    j.prepare_as("tool-5", "prepare-5", "fixture_echo", echo());
    let allowed = answer(&mut j, "prepare-5", PermissionDecision::ALLOW_ALWAYS).unwrap();
    assert_eq!(deliver(&mut j.runtime, allowed)["value"], "approved");
    j.settle();

    j.turn("read-only-turn", SessionAccessMode::ReadOnly);
    let refused = j.prepare_as("tool-6", "prepare-6", "bash", test);
    assert_eq!(
        request(&refused.egress()[0])["value"],
        Refusal::ReadOnly.message()
    );
    let asked = j.prepare_as("tool-7", "prepare-7", "fixture_echo", echo());
    assert!(!offers_always(&asked));
}
