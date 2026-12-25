use sage_acp_core::{NativeRpcReply, ResourceMapper, shell_command_may_mutate};
use sage_acp_protocol::{
    contract::{RequiredText, SageRootId},
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanState, SafeResourceRef, TextPhase,
        ToolCategory, ToolDetail, ToolExecution, UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_binding_codex::{
    CodexAdapter, IncomingEvent, IngressDisposition, NativeProjectRoot, OutgoingRequest, Platform,
};
use serde_json::json;

mod support;
use support::{live_adapter, turn_frame};

struct RepoMapper;
impl ResourceMapper for RepoMapper {
    fn map_existing(&self, abs: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        let rel = abs
            .replace('\\', "/")
            .strip_prefix("D:/repo/")
            .map(str::to_owned)
            .ok_or(UnavailableResourceReason::Foreign)?;
        if rel == "obsolete.txt" {
            return Err(UnavailableResourceReason::Missing);
        }
        SafeResourceRef::new(SageRootId::parse("root-par04").unwrap(), rel)
            .map_err(|_| UnavailableResourceReason::Unsupported)
    }
    fn map_missing_display(&self, abs: &str) -> Option<SafeResourceRef> {
        let norm = abs.replace('\\', "/");
        SafeResourceRef::new(
            SageRootId::parse("root-par04").unwrap(),
            norm.strip_prefix("D:/repo/")?,
        )
        .ok()
    }
    fn lexical_roots(&self) -> Vec<&std::path::Path> {
        vec![std::path::Path::new(r"D:\repo")]
    }
}

fn ingest(adapter: &mut CodexAdapter, frame: &serde_json::Value) -> IngressDisposition {
    adapter
        .ingest(&serde_json::to_vec(frame).unwrap(), &RepoMapper)
        .unwrap()
}

fn command_row(
    adapter: &mut CodexAdapter,
    id: &str,
    command: Option<&str>,
    action: serde_json::Value,
) -> (ToolCategory, String) {
    let frame = turn_frame(
        "item/completed",
        &json!({"item":{
            "type":"commandExecution","id":id,"command":command,"cwd":r"D:\repo",
            "status":"completed","commandActions":[action],"aggregatedOutput":"","exitCode":0
        }}),
    );
    let IngressDisposition::Events(events) = ingest(adapter, &frame) else {
        panic!("{frame} must produce events");
    };
    let Some(IncomingEvent::Item {
        payload: NormalizedPayload::ToolCall {
            category, label, ..
        },
        ..
    }) = events.first()
    else {
        panic!("one tool row, got {events:?}");
    };
    (*category, label.as_str().to_owned())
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

const PUSH: &str = r#""C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe" -Command 'git push -u origin main'"#;

#[test]
fn par04_captured_codex_turn_parity_contracts() {
    let mut adapter = live_adapter();
    let mut events = Vec::new();
    for line in include_str!("fixtures/codex-app-server-turn.jsonl")
        .lines()
        .filter(|l| !l.trim().is_empty())
    {
        if let IngressDisposition::Events(batch) =
            adapter.ingest(line.as_bytes(), &RepoMapper).unwrap()
        {
            events.extend(batch);
        }
    }

    let (ws_cat, ws_exec, ws_out) = completed_tool(&events, "ws_search").expect("ws_search");
    assert_eq!((ws_cat, ws_out), (ToolCategory::WebSearch, None));
    assert!(
        matches!(ws_exec.detail.as_deref(), Some(ToolDetail::WebSearch { query, sources }) if query.as_str() == "mermaid flowchart syntax" && sources.as_slice().len() == 5)
    );

    let (open_cat, open_exec, _) = completed_tool(&events, "ws_open").expect("ws_open");
    assert_eq!(open_cat, ToolCategory::Fetch);
    assert!(
        matches!(open_exec.detail.as_deref(), Some(ToolDetail::WebFetch { url, title, .. }) if url.as_str() == "https://example.com" && title.as_ref().map(|t| t.as_str()) == Some("Example Domain"))
    );

    assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::Item { id, lifecycle: ItemLifecycle::Started, tool_state: Some(ToolState::InProgress), payload: NormalizedPayload::ToolCall { category: ToolCategory::Create, .. }, .. } if id.external_id.as_str().ends_with("fc_add:edit"))));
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
    assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::Item { id, lifecycle: ItemLifecycle::Completed, payload: NormalizedPayload::FileChangeDiff { operation: FileChangeOperation::Created, .. }, .. } if id.external_id.as_str().ends_with("fc_add"))));

    assert_eq!(
        completed_tool(&events, "fc_del:edit").map(|t| t.0),
        Some(ToolCategory::Delete)
    );
    let (_, mcp_exec, _) = completed_tool(&events, "mcp_1").expect("mcp_1");
    assert!(
        matches!(mcp_exec.detail.as_deref(), Some(ToolDetail::Mcp { server, tool, display_title: Some(t), read_only: true }) if server.as_str() == "node_repl" && tool.as_str() == "js" && t.as_str() == "Verifying the three sandbox changes without writing files")
    );
    let (git_cat, git_exec, _) = completed_tool(&events, "exec_git").expect("exec_git");
    assert_eq!(git_cat, ToolCategory::Execute);
    assert!(
        matches!(git_exec.detail.as_deref(), Some(ToolDetail::Execute { display_command: Some(c) }) if c.as_str() == "git status")
    );
    for (suffix, want) in [
        ("exec_gci", ToolCategory::Execute),
        ("exec_search", ToolCategory::Execute),
        ("exec_read", ToolCategory::Read),
    ] {
        assert_eq!(
            completed_tool(&events, suffix).map(|t| t.0),
            Some(want),
            "{suffix}"
        );
    }
    assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::ChildLiveItem { item_id, payload: NormalizedPayload::ToolCall { category: ToolCategory::Read, .. }, .. } if item_id.as_str() == "exec_child_gc")));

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
            NormalizedPlanState::Skipped
        ]
    );
    assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::Item { id, lifecycle: ItemLifecycle::Completed, payload: NormalizedPayload::ThoughtSummary { summary, duration_ms: Some(1080), .. }, .. } if id.external_id.as_str().ends_with("rs_1") && summary.as_str().is_empty())));
    for (suffix, want) in [
        ("msg_commentary", Some(TextPhase::Commentary)),
        ("msg_final", Some(TextPhase::FinalAnswer)),
    ] {
        assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::Item { id, lifecycle: ItemLifecycle::Completed, payload: NormalizedPayload::Text { phase, .. }, .. } if id.external_id.as_str().ends_with(suffix) && *phase == want)));
    }
    assert!(events.iter().any(|ev| matches!(ev, IncomingEvent::ChildThreadItem { payload: NormalizedPayload::Collaboration { operation: Some(op), model: Some(m), reasoning_effort: Some(ef), .. }, .. } if op.as_str() == "started" && m.as_str() == "gpt-6.3-astra" && ef.as_str() == "xhigh")));
}

#[test]
fn only_plain_read_commands_are_shown_as_reads_and_the_rest_may_change_files() {
    let mut adapter = live_adapter();
    for (command, category) in [
        (
            "Get-Content -LiteralPath sample.py -Raw",
            ToolCategory::Read,
        ),
        ("Get-ChildItem -LiteralPath . -Force", ToolCategory::List),
        ("rg TODO src", ToolCategory::Search),
    ] {
        assert!(!shell_command_may_mutate(command), "{command}");
        let action = json!({"type":"unknown","command":command});
        let (shown, _) = command_row(&mut adapter, command, Some(command), action);
        assert_eq!(shown, category, "{command}");
    }
    for command in [
        "del foo.txt | Select-String x",
        "grep -rl foo . | xargs sed -i s/a/b/",
        "rg foo & del x",
        "ls && rm -rf x",
        "ls || rm -rf x",
        "ls; rm -rf x",
        "echo `rm -rf x`",
        "Select-String x f\ndel y",
        "Get-Content (ri x)",
        "Get-Content $(del x)",
        "Get-Content x | Set-Content y",
        "Get-Content a > b",
        "rg --pre rm foo .",
        "rg --pre=./x.sh foo",
        "sed -ni s/a/b/p f",
        "sed --in-place=.bak s/a/b/ f",
        "sed \"w out.txt\" f",
        "find . -name x -fprint out.txt",
        "find . -delete",
        "find . -exec rm {} +",
        "sort -o out.txt in.txt",
        "sort /O out in",
        "uniq in.txt out.txt",
        "tree -o out.txt",
        "awk -i inplace 1 f",
        "git diff --output=p.txt",
        "git grep -Orm foo",
        "git branch newname",
        "git -C /tmp/evil status",
        "file -C -m m",
        r"cat \' ; rm -rf x ; cat \'",
        "Get-Content \u{2018}a\"\u{2019}; Remove-Item -Recurse src; \u{2018}\"\u{2019}",
        r"echo payload >/dev/null\..\..\Users\me\x.bat",
        "./cat x",
        r".\git.exe status",
        "git.bat status",
        r#"bash -lc "cat x""#,
        "cmd /c dir",
        r#"powershell -NoProfile -Command "Get-Content x""#,
        "find *",
        "find [-]delete",
        "ls ?",
        "cat //host/share/x",
        r"Get-ChildItem -LiteralPath:\\host\share",
        "rg --file=//host/share/p x",
        "python -c print",
        "env cat x",
    ] {
        assert!(shell_command_may_mutate(command), "{command}");
        for kind in ["unknown", "read"] {
            let id = format!("{kind} {command}");
            let action = json!({"type":kind,"command":command});
            let (shown, _) = command_row(&mut adapter, &id, Some(command), action);
            assert_eq!(shown, ToolCategory::Execute, "{id}");
        }
    }
    let unknown = json!([{"type":"unknown","command":PUSH}]);
    for (id, actions) in [("push-bare", json!([])), ("push-unknown", unknown)] {
        let push = turn_frame(
            "item/completed",
            &json!({"item":{"type":"commandExecution","id":id,"command":PUSH,"cwd":r"D:\repo",
                "status":"completed","commandActions":actions,"aggregatedOutput":"","exitCode":0}}),
        );
        let IngressDisposition::Events(pushed) = ingest(&mut adapter, &push) else {
            panic!("events for {actions}");
        };
        let (_, push, _) = completed_tool(&pushed, id).expect(id);
        assert!(
            matches!(push.detail.as_deref(), Some(ToolDetail::Execute { display_command: Some(c) }) if c.as_str() == "git push -u origin main"),
            "{push:?}"
        );
    }
    let unnamed = json!({"type":"read","name":"a.txt"});
    let (shown, _) = command_row(&mut adapter, "no-command", None, unnamed);
    assert_eq!(shown, ToolCategory::Execute);

    let command = r"Get-Content -LiteralPath D:\repo\sample.py";
    let action = json!({"type":"read","command":command,"path":r"D:\repo\sample.py"});
    let (_, label) = command_row(&mut adapter, "workspace-path", Some(command), action);
    assert!(
        label.contains("sample.py") && !label.contains("[path]"),
        "{label}"
    );
}

#[test]
fn a_running_foreground_command_is_not_listed_as_a_background_terminal() {
    let mut adapter = live_adapter();
    let started = json!({"item":{"type":"commandExecution","id":"fg_read","processId":"pid-fg",
        "command":"Get-Content Cargo.toml","cwd":r"D:\repo","status":"inProgress"}});
    ingest(&mut adapter, &turn_frame("item/started", &started));
    adapter
        .background_terminals(901, &sage_acp_core::TerminalAction::List)
        .unwrap();
    let listed = ingest(
        &mut adapter,
        &json!({"id":901,"result":{"data":[
            {"processId":"pid-fg","command":"Get-Content Cargo.toml"},
            {"processId":"pid-tail","command":"tail -f server.log"}
        ]}}),
    );
    let IngressDisposition::Terminals(Some(NativeRpcReply::BackgroundTerminals(terminals))) =
        listed
    else {
        panic!("expected background terminals, got {listed:?}");
    };
    let handles: Vec<&str> = terminals.iter().map(|t| t.handle.as_str()).collect();
    assert_eq!(handles, ["pid-tail"]);
}

#[test]
fn a_fork_is_a_lasting_thread_in_its_project_cut_after_the_chosen_turn() {
    let thread = RequiredText::new("threadId", "thread-par04").unwrap();
    let root = NativeProjectRoot::new(Platform::LinuxX86_64, "/repo".into()).unwrap();
    let fork = OutgoingRequest::fork(902, &thread, Some(&root), Some("turn-abc")).unwrap();
    let fork: serde_json::Value = serde_json::from_slice(&fork.bytes).unwrap();
    assert_eq!(fork["method"], "thread/fork");
    assert_eq!(fork["params"]["ephemeral"], false);
    assert_eq!(fork["params"]["excludeTurns"], true);
    assert_eq!(fork["params"]["lastTurnId"], "turn-abc");
    assert_eq!(fork["params"]["cwd"], "/repo");
    assert!(fork["params"].get("beforeTurnId").is_none());
}

#[test]
fn each_reviewer_decision_is_one_plain_line_in_its_turn() {
    let mut adapter = live_adapter();
    let mut say =
        |method: &str, extra: serde_json::Value| ingest(&mut adapter, &turn_frame(method, &extra));
    let command = |id: &str, command: &str| json!({"item":{"type":"commandExecution","id":id,"command":command,"cwd":"D:\\repo","status":"inProgress","commandActions":[{"type":"unknown","command":command}]}});
    say("item/started", command("c1", "Remove-Item old -Recurse"));
    say("item/started", command("c2", "login --password hunter2"));
    say(
        "item/started",
        json!({"item":{"type":"fileChange","id":"f1","status":"inProgress","changes":[{"path":"D:\\repo\\obsolete.txt","kind":{"type":"add"},"diff":"x"}]}}),
    );
    for (target, action, status, line) in [
        (
            Some("c1"),
            json!({"type":"command"}),
            "approved",
            "Codex's reviewer approved (risk: high): Remove-Item old -Recurse",
        ),
        (
            Some("c2"),
            json!({"type":"command"}),
            "denied",
            "Codex's reviewer denied (risk: high): a command",
        ),
        (
            Some("f1"),
            json!({"type":"applyPatch"}),
            "approved",
            "Codex's reviewer approved (risk: high): Create obsolete.txt",
        ),
        (
            None,
            json!({"type":"networkAccess","host":"example.com"}),
            "timedOut",
            "Codex's reviewer ran out of time (risk: high): network access to example.com",
        ),
    ] {
        let review = json!({"reviewId":line,"targetItemId":target,"action":action,"review":{"status":status,"riskLevel":"high","rationale":"because C:\\a\\b"}});
        let warning = if status == "timedOut" {
            "Automatic approval review timed out while evaluating the requested approval.".into()
        } else {
            format!(
                "Automatic approval review {status} (risk: high, authorization: high): because C:\\a\\b"
            )
        };
        assert_eq!(
            say("guardianWarning", json!({"message":warning})),
            IngressDisposition::IgnoredLate
        );
        let IngressDisposition::Events(events) =
            say("item/autoApprovalReview/completed", review.clone())
        else {
            panic!("{line}");
        };
        let [
            IncomingEvent::Item {
                lifecycle: ItemLifecycle::Completed,
                payload:
                    NormalizedPayload::ToolCall {
                        category: ToolCategory::Think,
                        label,
                        ..
                    },
                ..
            },
        ] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!(label.as_str(), line);
        assert_eq!(
            say("item/autoApprovalReview/completed", review),
            IngressDisposition::DuplicateTerminal
        );
    }
}
