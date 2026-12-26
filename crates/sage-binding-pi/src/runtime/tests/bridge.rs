use super::*;
use crate::bridge::Refusal;
use SessionAccessMode::{AcceptEdits, Ask, FullAccess, ReadOnly, WorkspaceWrite};
use sage_acp_core::AdapterBatch;
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};

fn write_args(content: &str) -> Value {
    json!({"path":"a.txt","content":content})
}

fn asked_to_write(content: &str) -> Journey {
    let mut j = Journey::new(WorkspaceWrite);
    assert!(asks(&j.prepare("write", write_args(content))));
    j
}

#[test]
fn pi_bridge_journey_asked_allowed_and_single_use_write_emits_saved_pair() {
    let mut j = asked_to_write("new content");
    j.allow();
    assert_eq!(j.file("a.txt"), None);
    let batch = j.commit();
    assert!(
        matches!(batch.events(), [AdapterEvent::Item { .. }, AdapterEvent::FilePair { old_text, new_text, .. }] if old_text.is_empty() && new_text == "new content")
    );
    assert_eq!(reply(&batch), "written");
    assert_eq!(j.file("a.txt").as_deref(), Some("new content"));
    let replay = j.dialog("commit-2", "sage.pi.commit.v1", "tool-1");
    assert_refused(&replay, Refusal::NotApproved);
    j.assert_nothing_pending();
}

#[test]
fn pi_bridge_300kib_edit_writes_and_degrades_to_summary_only_without_teardown() {
    let big = "line-of-text-for-300kib-edit\n".repeat(11_000);
    let mut j = asked_to_write(&big);
    j.allow();
    let batch = j.commit();
    assert!(
        matches!(
            batch.events(),
            [AdapterEvent::Item {
                payload: NormalizedPayload::FileChangeDiff {
                    truncated: true,
                    pair_available: false,
                    ..
                },
                ..
            }]
        ),
        "{:?}",
        batch.events()
    );
    assert_eq!(reply(&batch), "written");
    assert_eq!(j.file("a.txt"), Some(big));
}

#[test]
fn extension_tool_approvals_work_in_both_access_modes_and_free_the_pending_slot() {
    let args = json!({"text":"hello", "path":17});
    for mode in [ReadOnly, WorkspaceWrite] {
        let mut j = Journey::new(mode);
        let batch = j.prepare("fixture_echo", args.clone());
        let Some(AdapterEvent::PermissionRequest {
            payload:
                NormalizedPayload::PermissionRequest {
                    category, summary, ..
                },
            ..
        }) = batch.events().last()
        else {
            panic!("extension approval: {:?}", batch.events());
        };
        assert_eq!(*category, ToolCategory::Extension);
        let shown = summary
            .as_str()
            .strip_prefix("Allow extension tool fixture_echo?\n")
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(shown).unwrap(), args);
        j.allow();
        j.assert_nothing_pending();
        assert!(asks(&j.prepare_as(
            "tool-2",
            "prepare-2",
            "another_tool",
            json!({})
        )));
        assert_eq!(
            j.answer("prepare-2", PermissionDecision::DENY),
            Refusal::Denied.message()
        );
        j.assert_nothing_pending();
    }
}

#[test]
fn an_extension_named_like_a_managed_tool_stays_an_extension_and_oversize_is_refused() {
    let mut j = Journey::new(ReadOnly);
    let start = json!({"type":"tool_execution_start","toolCallId":"custom","toolName":"write",
        "args":{"path":17}});
    feed(&mut j.runtime, start, "tool start");
    let batch = j.dialog(
        "custom-approval",
        "sage.pi.prepare.v1",
        &json!({"version":1,"toolCallId":"custom","tool":"write","kind":"extension",
            "label":"Custom writer","args":{"path":17}})
        .to_string(),
    );
    assert!(
        matches!(batch.events(), [AdapterEvent::Item { payload: NormalizedPayload::ToolCall {
        category: ToolCategory::Extension, label, .. }, .. }, AdapterEvent::PermissionRequest {
        payload: NormalizedPayload::PermissionRequest { category: ToolCategory::Extension, summary, .. }, ..
    }] if label.as_str() == "Custom writer" && summary.as_str() == "Allow extension tool write (Custom writer)?\n{\"path\":17}")
    );
    assert_eq!(
        j.answer("custom-approval", PermissionDecision::AllowOnce),
        "approved"
    );
    let end = tool_end("custom", text_content("Custom operation complete"));
    let ended = feed(&mut j.runtime, end, "tool end");
    assert!(matches!(sole_item(&ended).0, NormalizedPayload::ToolCall {
        category: ToolCategory::Extension, output_summary: Some(output), ..
    } if output.as_str() == "Custom operation complete"));

    let mut j = Journey::new(WorkspaceWrite);
    let oversized = j.prepare("fixture_echo", json!({"text":"x".repeat(262_144)}));
    assert_refused(&oversized, Refusal::TooLarge);
    j.assert_nothing_pending();
}

#[test]
fn pi_bridge_journey_conflict_and_unwritten_approval_deny_commit() {
    let mut j = asked_to_write("agent");
    assert_refused(&j.commit(), Refusal::NotApproved);
    assert_eq!(j.file("a.txt"), None);

    let mut j = asked_to_write("agent");
    j.allow();
    std::fs::write(j.root.join("a.txt"), "user").unwrap();
    assert_eq!(reply(&j.commit()), Refusal::Changed.message());
    assert_eq!(j.file("a.txt").as_deref(), Some("user"));
}

#[test]
fn pi_bridge_journey_denied_permission_and_cancel_clear_pending_bytes() {
    let mut j = asked_to_write("agent");
    assert_eq!(
        j.answer("prepare-1", PermissionDecision::DENY),
        Refusal::Denied.message()
    );
    j.assert_nothing_pending();
    assert_eq!(j.file("a.txt"), None);
    let end = json!({"type":"tool_execution_end","toolCallId":"tool-1","toolName":"write",
        "result":{"content":text_content("refused")},"isError":true});
    let ended = feed(&mut j.runtime, end, "refused tool ends");
    assert!(any_event(&ended, |event| matches!(
        event,
        AdapterEvent::Item {
            tool_state: Some(ToolState::Declined),
            ..
        }
    )));

    let mut j = asked_to_write("agent");
    j.runtime.command(AdapterCommand::Cancel).unwrap();
    j.assert_nothing_pending();
}

#[test]
fn a_written_refusal_reason_reaches_the_bridge_after_sages_fixed_lead() {
    let mut j = Journey::new(WorkspaceWrite);
    let card = j.prepare("write", write_args("agent"));
    assert!(matches!(
        card.events().last(),
        Some(AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest {
                accepts_deny_reason: true,
                ..
            },
            ..
        })
    ));
    let reason = sage_acp_protocol::permissions::DenyReason::parse("approved").unwrap();
    assert_eq!(
        j.answer("prepare-1", PermissionDecision::Deny(reason)),
        format!("{}. The user said:\napproved", Refusal::Denied.message())
    );
    assert_eq!(j.file("a.txt"), None);
}

#[test]
fn pi_bridge_write_authority_ends_with_the_turn_that_granted_it() {
    let mut j = asked_to_write("agent");
    j.allow();
    j.settle();
    j.assert_nothing_pending();
    assert_refused(&j.commit(), Refusal::Inactive);

    j.turn("read-only-turn", ReadOnly);
    let later = j.prepare_as("tool-2", "prepare-2", "write", write_args("later"));
    assert_refused(&later, Refusal::ReadOnly);
    assert_eq!(j.file("a.txt"), None);
}

#[test]
fn pi_without_admitted_bridge_refuses_write_dialogs_even_in_write_mode() {
    let mut j = Journey::with_bridge(WorkspaceWrite, false);
    assert!(!j.runtime.snapshot().permission_reject_reason);
    let body = json!({"version":1,"toolCallId":"tool-1","tool":"write","args":write_args("agent")});
    let prepare = j.dialog("prepare-1", "sage.pi.prepare.v1", &body.to_string());
    assert_refused(&prepare, Refusal::Unsupported);
    assert_refused(&j.commit(), Refusal::Unsupported);
    assert_eq!(j.file("a.txt"), None);
}

#[test]
fn pi_bridge_rejects_sensitive_and_oversized_dialog_ids() {
    let mut j = Journey::new(WorkspaceWrite);
    for id in [String::new(), "x".repeat(513), "/private/identity".into()] {
        let dialog = json!({"type":"extension_ui_request","method":"input","id":id,
            "title":"sage.pi.prepare.v1","placeholder":"{}"});
        assert!(j.runtime.ingest(&frame(dialog), &Mapper).is_err(), "{id}");
    }
    j.assert_nothing_pending();
}

#[test]
fn pi_bridge_refuses_protected_aliases_and_paths_the_prompt_cannot_show() {
    let mut j = Journey::new(WorkspaceWrite);
    std::fs::create_dir(j.root.join(".git")).unwrap();
    std::fs::write(j.root.join(".git/config"), "[core]\n").unwrap();
    let long = format!("{}.txt", "d".repeat(480));
    for path in [".GIT/config", "right\u{202e}txt.exe", long.as_str()] {
        let batch = j.prepare_as(path, path, "write", json!({"path":path,"content":"bad"}));
        assert_refused(&batch, Refusal::ProtectedPath);
    }
    assert_eq!(j.file(".git/config").as_deref(), Some("[core]\n"));
    j.assert_nothing_pending();
}

#[test]
fn pi_bridge_expired_prompt_is_withdrawn_durably_and_frees_the_turn() {
    let mut j = asked_to_write("first");
    let question = json!({"type":"extension_ui_request","method":"input","id":"waiting",
        "title":"Name?"});
    let waiting = feed(&mut j.runtime, question, "question");
    assert!(matches!(waiting.events(), [AdapterEvent::Absorbed]));

    let withdrawn = j.dialog("withdraw-1", "sage.pi.withdraw.v1", "tool-1");
    assert!(matches!(
        withdrawn.events(),
        [AdapterEvent::PermissionResolved { external_request_id, state: ServerRequestState::Cancelled, .. }]
            if external_request_id.as_str() == "prepare-1"
    ));
    assert_eq!(reply(&withdrawn), Refusal::Withdrawn.message());
    j.assert_nothing_pending();
    let answer = withdrawn.into_parts().1.remove(0);
    if answer.token().is_mandatory() {
        j.runtime.commit_mandatory_egress(answer.token()).unwrap();
    }
    assert!(j.runtime.answers_delivered(&Mapper).unwrap().is_none());
    deliver(&mut j.runtime, answer);
    let next = j
        .runtime
        .answers_delivered(&Mapper)
        .unwrap()
        .expect("withdrawal releases the waiting question");
    assert!(
        matches!(next.events(), [AdapterEvent::PermissionRequest { external_request_id, .. }] if external_request_id.as_str() == "waiting")
    );
    let ada = serde_json::from_value(json!([{"questionId":"answer","text":"Ada"}])).unwrap();
    assert_eq!(j.answer("waiting", PermissionDecision::Answer(ada)), "Ada");
    let late = resolve_permission("prepare-1", PermissionDecision::AllowOnce);
    assert!(j.runtime.command(late).is_err());
    let second = j.prepare_as("tool-2", "prepare-2", "write", write_args("second"));
    assert!(asks(&second));
    assert_eq!(j.file("a.txt"), None);
}

#[test]
fn pi_bridge_approval_recorded_before_expiry_still_commits() {
    let mut j = asked_to_write("agent");
    j.allow();
    let settled = j.dialog("withdraw-1", "sage.pi.withdraw.v1", "tool-1");
    assert!(settled.events().is_empty());
    assert_eq!(reply(&settled), "approved");
    assert_eq!(reply(&j.commit()), "written");
    assert_eq!(j.file("a.txt").as_deref(), Some("agent"));
}

#[test]
fn pi_bridge_journey_shell_command_asks_and_its_approval_frees_the_slot() {
    let mut j = Journey::new(WorkspaceWrite);
    let test = json!({"command":"cargo test"});
    let batch = j.prepare("bash", test.clone());
    let [
        AdapterEvent::Item { .. },
        AdapterEvent::PermissionRequest {
            payload:
                NormalizedPayload::PermissionRequest {
                    category: ToolCategory::Execute,
                    summary,
                    ..
                },
            ..
        },
    ] = batch.events()
    else {
        panic!("a command did not ask: {:?}", batch.events());
    };
    assert!(summary.as_str().ends_with("\ncargo test"), "{summary:?}");
    j.allow();
    let started = j.runtime.answers_delivered(&Mapper).unwrap().unwrap();
    assert!(matches!(
        started.events(),
        [AdapterEvent::Item {
            tool_state: Some(ToolState::InProgress),
            ..
        }]
    ));
    j.assert_nothing_pending();
    assert_refused(&j.commit(), Refusal::NotApproved);
    let replay = j.prepare_as("tool-1", "prepare-2", "bash", test);
    assert_refused(&replay, Refusal::Replayed);
    let build = json!({"command":"cargo build"});
    assert!(asks(&j.prepare_as("tool-2", "prepare-3", "bash", build)));
}

#[test]
fn pi_1_5_tools_preserve_search_patterns_commands_extension_tools_and_exit_codes() {
    use ToolCategory::{Execute, Mcp, Search, Think};
    let mut j = Journey::new(WorkspaceWrite);
    for (name, args, category, label, input) in [
        (
            "grep",
            json!({"pattern":"Tool"}),
            Search,
            "Search Tool",
            "Tool",
        ),
        (
            "find",
            json!({"pattern":"*.rs"}),
            Search,
            "Find *.rs",
            "*.rs",
        ),
        (
            "bash",
            json!({"command":"cargo test"}),
            Execute,
            "cargo test",
            "cargo test",
        ),
        (
            "codemode",
            json!({"code":"return 1"}),
            Execute,
            "codemode: return 1",
            "return 1",
        ),
        (
            "tool_search",
            json!({"query":"github"}),
            Search,
            "Search tools: github",
            "github",
        ),
        (
            "ask_question",
            json!({"question":"Go?"}),
            Think,
            "Ask user",
            "Go?",
        ),
        (
            "mcp__github__list_prs",
            json!({"state":"open"}),
            Mcp,
            "list_prs",
            "open",
        ),
    ] {
        let start = json!({"type":"tool_execution_start","toolCallId":name,"toolName":name,
            "args":args});
        let batch = feed(&mut j.runtime, start, name);
        let NormalizedPayload::ToolCall {
            category: shown_category,
            label: shown_label,
            input_summary: Some(shown_input),
            ..
        } = sole_item(&batch).0
        else {
            panic!("{name}: {:?}", batch.events());
        };
        assert_eq!(*shown_category, category, "{name}");
        assert!(shown_label.as_str().starts_with(label), "{shown_label:?}");
        assert!(shown_input.as_str().contains(input), "{shown_input:?}");
    }
    let end = json!({"type":"tool_execution_end","toolCallId":"bash","toolName":"bash",
        "isError":true,"result":{"content":[],"details":{"exitCode":101}}});
    let ended = feed(&mut j.runtime, end, "bash end");
    assert_eq!(exit_code(&ended).1, Some(101));
}

fn exit_code(batch: &AdapterBatch) -> (ItemLifecycle, Option<i32>) {
    let (NormalizedPayload::ToolCall { execution, .. }, lifecycle) = sole_item(batch) else {
        panic!("expected a tool end: {:?}", batch.events());
    };
    (*lifecycle, execution.exit_code)
}

#[test]
fn a_failed_command_keeps_pis_text_only_exit_code() {
    use ItemLifecycle::{Completed, Failed};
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
        let mut runtime = Journey::new(FullAccess).runtime;
        let args = match tool {
            "bash" => json!({"command":"cargo build"}),
            _ => json!({"path":"a.txt"}),
        };
        let start = json!({"type":"tool_execution_start","toolCallId":"tool-1","toolName":tool,
            "args":args});
        feed(&mut runtime, start, "tool start");
        let mut end = tool_end("tool-1", text_content(text));
        end["toolName"] = json!(tool);
        end["isError"] = json!(is_error);
        let ended = feed(&mut runtime, end, "tool end");
        assert_eq!(exit_code(&ended), expected, "{text:?}");
    }
}

#[test]
fn each_mode_asks_only_for_what_it_says() {
    let approved = Some("approved");
    let read_only = Some(Refusal::ReadOnly.message());
    let outside = Some(Refusal::OutsideWorkspace.message());
    let unshowable = Some(Refusal::Undisplayable.message());
    let heredoc = "cat <<END > b.txt\none\u{200b}\n\ntwo\nEND";
    for (mode, tool, value, answer) in [
        (ReadOnly, "write", "a.txt", read_only),
        (ReadOnly, "bash", "touch a.txt", read_only),
        (ReadOnly, "powershell", "New-Item a.txt", read_only),
        (Ask, "write", "a.txt", None),
        (Ask, "bash", "git status", None),
        (Ask, "powershell", "New-Item a.txt", None),
        (WorkspaceWrite, "bash", "git status", approved),
        (WorkspaceWrite, "bash", "rg TODO src", approved),
        (WorkspaceWrite, "bash", "cargo test", None),
        (WorkspaceWrite, "bash", "ls; rm x", None),
        (WorkspaceWrite, "bash", "cat a.txt > b.txt", None),
        (AcceptEdits, "write", "a.txt", approved),
        (AcceptEdits, "write", "../a.txt", outside),
        (AcceptEdits, "bash", "git status", None),
        (AcceptEdits, "bash", heredoc, unshowable),
        (AcceptEdits, "powershell", "New-Item a.txt", None),
        (FullAccess, "write", "a.txt", approved),
        (FullAccess, "write", "../a.txt", outside),
        (FullAccess, "bash", heredoc, approved),
        (FullAccess, "powershell", "New-Item a.txt", approved),
    ] {
        let case = format!("{mode:?} {tool} {value}");
        let args = if tool == "write" {
            json!({"path":value,"content":"agent"})
        } else {
            json!({"command":value})
        };
        let mut j = Journey::new(mode);
        let batch = j.prepare(tool, args);
        assert_eq!(asks(&batch), answer.is_none(), "{case}");
        match answer {
            None => assert!(batch.egress().is_empty(), "{case}"),
            Some(answer) => {
                assert!(batch.events().is_empty(), "{case}");
                assert_eq!(reply(&batch), answer, "{case}");
            }
        }
        let written = tool == "write" && answer == approved;
        assert_eq!(reply(&j.commit()) == "written", written, "{case}");
        assert_eq!(j.file("a.txt").is_some(), written, "{case}");
    }
}

#[test]
fn a_long_turn_in_full_access_does_not_run_into_the_limit_for_questions() {
    let mut j = Journey::new(FullAccess);
    for call in 0..40 {
        let (tool, id) = (format!("tool-{call}"), format!("prepare-{call}"));
        let batch = j.prepare_as(&tool, &id, "bash", json!({"command":"cargo test"}));
        assert_eq!(reply(&batch), "approved", "{call}");
    }
}

#[test]
fn dont_ask_again_covers_only_the_same_request_in_later_turns_and_never_an_edit() {
    let mut j = Journey::new(Ask);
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
    let test = json!({"command":"cargo test"});
    let echo = json!({"text":"hello"});
    assert!(offers_always(&j.prepare("bash", test.clone())));
    let scope = sage_acp_protocol::contract::SafeText::new("alwaysScopeId", "session").unwrap();
    assert_eq!(
        j.answer("prepare-1", PermissionDecision::AllowAlways(Some(scope))),
        "approved"
    );
    j.settle();

    j.turn("next-turn", Ask);
    let same = j.prepare_as("tool-2", "prepare-2", "bash", test.clone());
    assert_eq!(reply(&same), "approved");
    let other = json!({"command":"cargo test --all"});
    let other = j.prepare_as("tool-3", "prepare-3", "bash", other);
    assert!(offers_always(&other));
    j.settle();

    j.turn("edit-turn", Ask);
    let edit = j.prepare_as("tool-4", "prepare-4", "write", write_args("agent"));
    assert!(!offers_always(&edit));
    let always = resolve_permission("prepare-4", PermissionDecision::ALLOW_ALWAYS);
    assert!(j.runtime.command(always).is_err());
    j.settle();

    j.turn("extension-turn", Ask);
    j.prepare_as("tool-5", "prepare-5", "fixture_echo", echo.clone());
    assert_eq!(
        j.answer("prepare-5", PermissionDecision::ALLOW_ALWAYS),
        "approved"
    );
    j.settle();

    j.turn("read-only-turn", ReadOnly);
    let refused = j.prepare_as("tool-6", "prepare-6", "bash", test);
    assert_refused(&refused, Refusal::ReadOnly);
    let asked = j.prepare_as("tool-7", "prepare-7", "fixture_echo", echo);
    assert!(!offers_always(&asked));
}
