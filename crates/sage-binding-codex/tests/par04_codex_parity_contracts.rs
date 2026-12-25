//! Black-box contract tests for PAR-04 Codex binding parity + Z1 mutating-shell safety.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_acp_core::{InstalledHarness, NoResources, Prompt, ResourceMapper};
use sage_acp_protocol::{
    codex_protocol::PINNED_CODEX_VERSION,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageRootId},
    intent::{
        FileChangeOperation, NormalizedPayload, NormalizedPlanState, SafeResourceRef, TextPhase,
        ToolCategory, ToolDetail, ToolExecution, UnavailableResourceReason,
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

fn live_adapter() -> CodexAdapter {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sage-par04-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    #[cfg(windows)]
    let exe = {
        let pkg = dir.join("node_modules/@openai/codex");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("package.json"), br#"{"name":"@openai/codex"}"#).unwrap();
        let path = dir.join("codex.cmd");
        sage_test_support::test_executable::write(
            &path,
            format!("@echo off\r\necho codex-cli {PINNED_CODEX_VERSION}\r\n"),
        )
        .unwrap();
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
        .unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&path, perms).unwrap();
        path
    };
    let reg = startup_codex_binding_registration();
    assert!(admit_discovered_codex_with_config_dir(
        &reg,
        Some(InstalledHarness {
            id: "codex",
            executable: exe,
            version: None
        }),
        dir.to_str()
    ));
    let binding = reg.refresh().unwrap();
    let _ = fs::remove_dir_all(&dir);

    let mut adapter = CodexAdapter::from_admitted_binding(
        &binding,
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("par04-session").unwrap(),
    );
    adapter.initialize(1).unwrap();
    let home = if cfg!(windows) {
        r"C:\Users\user\.codex"
    } else {
        "/tmp/codex-home"
    };
    let init = json!({"id":1,"result":{"userAgent":format!("sage/{PINNED_CODEX_VERSION} (Windows 10.0; x86_64) unknown"),"codexHome":home}});
    adapter
        .ingest(&serde_json::to_vec(&init).unwrap(), &NoResources)
        .unwrap();
    let root = adapter
        .project_root(if cfg!(windows) { r"D:\repo" } else { "/repo" }.into())
        .unwrap();
    adapter.start(2, &root, None).unwrap();
    adapter
        .ingest(
            br#"{"id":2,"result":{"thread":{"id":"thread-par04"}}}"#,
            &NoResources,
        )
        .unwrap();
    adapter
        .prompt(
            3,
            &Prompt::new("p", "run parity").unwrap(),
            &RequiredText::new("c", "client-par04").unwrap(),
        )
        .unwrap();
    let started = br#"{"method":"turn/started","params":{"threadId":"thread-par04","turn":{"id":"turn-par04","status":"inProgress"}}}"#;
    adapter.ingest(started, &NoResources).unwrap();
    adapter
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
    for line in CODEX_FIXTURE.lines().filter(|l| !l.trim().is_empty()) {
        if let IngressDisposition::Events(batch) =
            adapter.ingest(line.as_bytes(), &RepoMapper).unwrap()
        {
            events.extend(batch);
        }
    }

    // 1. webSearch[search]: structured sources (>=5), no raw JSON in output_summary (Z5).
    let (ws_cat, ws_exec, ws_out) = completed_tool(&events, "ws_search").expect("ws_search");
    assert_eq!((ws_cat, ws_out), (ToolCategory::WebSearch, None));
    assert!(
        matches!(ws_exec.detail.as_deref(), Some(ToolDetail::WebSearch { query, sources }) if query.as_str() == "mermaid flowchart syntax" && sources.as_slice().len() == 5)
    );

    // 2. webSearch[openPage] -> Fetch + WebFetch.
    let (open_cat, open_exec, _) = completed_tool(&events, "ws_open").expect("ws_open");
    assert_eq!(open_cat, ToolCategory::Fetch);
    assert!(
        matches!(open_exec.detail.as_deref(), Some(ToolDetail::WebFetch { url, title, .. }) if url.as_str() == "https://example.com" && title.as_ref().map(|t| t.as_str()) == Some("Example Domain"))
    );

    // 3. fileChange(add) -> started InProgress + Create + FileChange detail + FileChangeDiff.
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

    // 4-7. delete, mcpToolCall display_title/read_only, unwrapped PowerShell display_command, explore.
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
    // V6: display-only grouping classifies plain Codex commandActions (exec_read, exec_child_gc)
    // as Read while piped/mutating commands stay Execute; safety/edit_scope never trusts display.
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

    // 8-10. Plan states, empty-summary reasoning duration, agentMessage phase, subAgentActivity metadata.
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

    // 11. Z1/W1/V2/T1: plain bare-verb commands classify as Read/List/Search; wrappers, globs,
    // extensions, paths, and mutating commands stay Execute.
    let mut neg = live_adapter();
    for (id, cmd, want) in [
        (
            "plain_read",
            "Get-Content -LiteralPath sample.py -Raw",
            ToolCategory::Read,
        ),
        (
            "plain_list",
            "Get-ChildItem -LiteralPath . -Force",
            ToolCategory::List,
        ),
        ("plain_search", "rg TODO src", ToolCategory::Search),
    ] {
        assert!(
            !sage_acp_core::shell_command_may_mutate(cmd),
            "plain {cmd:?}"
        );
        let msg = json!({"method":"item/completed","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":id,"command":cmd,"cwd":"D:\\repo","status":"completed","commandActions":[{"type":"unknown","command":cmd}],"aggregatedOutput":"","exitCode":0}}});
        let IngressDisposition::Events(batch) = neg
            .ingest(&serde_json::to_vec(&msg).unwrap(), &RepoMapper)
            .unwrap()
        else {
            panic!("events {id}");
        };
        assert_eq!(completed_tool(&batch, id).map(|t| t.0), Some(want), "{id}");
    }
    for (idx, (action_type, cmd)) in [
        ("unknown", "del foo.txt | Select-String x"),
        ("unknown", "Stop-Process -Name x | Select-String y"),
        ("unknown", "grep -rl foo . | xargs sed -i s/a/b/"),
        ("unknown", "rg --files | xargs rm"),
        ("unknown", "rg foo & del x"),
        ("unknown", "ls && rm -rf x"),
        ("unknown", "ls || rm -rf x"),
        ("unknown", "echo `rm -rf x`"),
        ("unknown", "Select-String x f\ndel y"),
        ("unknown", "Get-Content (ri x)"),
        ("unknown", "Get-Content $(del x)"),
        ("unknown", "Get-Content x | Out-File y"),
        ("unknown", "gci *.log | ri"),
        ("unknown", "ls | Rename-Item a b"),
        ("unknown", "Get-Content x | Set-Content y"),
        ("unknown", "ls; rm -rf x"),
        ("unknown", "Get-Content a > b"),
        ("unknown", "rg --pre rm foo ."),
        ("search", "rg --pre=./x.sh foo"),
        ("unknown", "sed -ni s/a/b/p f"),
        ("unknown", "sed --in-place=.bak s/a/b/ f"),
        ("unknown", "sed \"w out.txt\" f"),
        ("unknown", "sed \"1e rm -rf x\" f"),
        ("unknown", "find . -name x -fprint out.txt"),
        ("unknown", "find . -delete"),
        ("unknown", "find . -exec rm {} +"),
        ("unknown", "sort -o out.txt in.txt"),
        ("unknown", "sort /O out in"),
        ("unknown", "uniq in.txt out.txt"),
        ("unknown", "tree -o out.txt"),
        ("unknown", "awk -i inplace 1 f"),
        ("unknown", "awk -f script.awk f"),
        ("unknown", "git diff --output=p.txt"),
        ("unknown", "git log --output=p.txt"),
        ("unknown", "git show --output=p.txt"),
        ("unknown", "git grep -Orm foo"),
        ("unknown", "git branch newname"),
        ("unknown", "git branch -c a b"),
        ("unknown", "file -C -m m"),
        ("read", "Get-Content a > b"),
        ("listFiles", "ls && rm -rf x"),
        // V2 scope-cut bypasses: quotes, escapes, smart quotes, cmd ^", redirect path tricks,
        // multi-letter Windows /SWITCH, path-qualified binaries, and git -C arbitrary repo config.
        ("unknown", r"cat \' ; rm -rf x ; cat \'"),
        ("unknown", r"cat $'a\'b' ; rm x ; echo $'\''"),
        (
            "unknown",
            "Get-Content \u{2018}a\"\u{2019}; Remove-Item -Recurse src; \u{2018}\"\u{2019}",
        ),
        ("unknown", "cmd /c type ' & del /q target & echo '"),
        ("unknown", "cmd /c type ^\" & del target & echo ^\""),
        ("unknown", r"echo payload >/dev/null\..\..\Users\me\x.bat"),
        ("unknown", r"type a 2>nul\..\important.txt"),
        ("unknown", "cmd /c sort /OUTPUT out.txt in.txt"),
        ("unknown", "./cat x"),
        ("unknown", r".\git.exe status"),
        ("unknown", "node_modules/.bin/tree"),
        ("unknown", "git -C /tmp/evil status"),
        // T1 final simplification: all shell wrappers/interpreters, path-qualified wrappers,
        // extensions (.bat/.exe), all globs/brackets (* ? [ ]), cmd /c, and //host UNC paths.
        ("unknown", r#"./bash -lc "cat x""#),
        ("unknown", r#"bash -lc "cat x""#),
        ("unknown", r#"C:\Users\Public\bash.exe -lc "ls""#),
        ("unknown", r"C:\Users\Public\cmd.exe /c dir"),
        ("unknown", r".\cmd.exe /c dir"),
        ("unknown", "cmd /c git status"),
        ("unknown", "cmd /c dir"),
        (
            "unknown",
            r#"powershell -NoProfile -Command "Get-Content x""#,
        ),
        ("unknown", r#"pwsh -Command "ls""#),
        ("unknown", "git.bat status"),
        ("unknown", "find *"),
        ("unknown", "find [-]delete"),
        ("unknown", "rg x *"),
        ("unknown", "rg x [-][-]pre=sh"),
        ("unknown", "ls ?"),
        ("unknown", "cat //host/share/x"),
        ("unknown", "Get-Content -Path://host/share/x"),
        ("unknown", r"Get-ChildItem -LiteralPath:\\host\share"),
        ("unknown", "grep -f//host/share/p x"),
        ("unknown", "rg --file=//host/share/p x"),
        ("unknown", "git blame --contents=//host/share/f f"),
        ("unknown", "python -c print"),
        ("unknown", "node -e 1"),
        ("unknown", "env cat x"),
        ("unknown", "busybox ls"),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(
            sage_acp_core::shell_command_may_mutate(cmd),
            "W1 must classify as mutating: {cmd:?}"
        );
        let id = format!("mut_{idx}");
        let msg = json!({"method":"item/completed","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":id,"command":cmd,"cwd":"D:\\repo","status":"completed","commandActions":[{"type":action_type,"command":cmd}],"aggregatedOutput":"","exitCode":0}}});
        let IngressDisposition::Events(batch) = neg
            .ingest(&serde_json::to_vec(&msg).unwrap(), &RepoMapper)
            .unwrap()
        else {
            panic!("events {cmd:?}");
        };
        assert_eq!(
            completed_tool(&batch, &id).map(|t| t.0),
            Some(ToolCategory::Execute),
            "{action_type}: {cmd:?}"
        );
    }
    // V2: missing raw command on both item and action must fail closed to Execute.
    let no_cmd = json!({"method":"item/completed","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":"mut_no_cmd","command":null,"cwd":"D:\\repo","status":"completed","commandActions":[{"type":"read","name":"a.txt"}],"aggregatedOutput":"","exitCode":0}}});
    let IngressDisposition::Events(batch) = neg
        .ingest(&serde_json::to_vec(&no_cmd).unwrap(), &RepoMapper)
        .unwrap()
    else {
        panic!("events mut_no_cmd");
    };
    assert_eq!(
        completed_tool(&batch, "mut_no_cmd").map(|t| t.0),
        Some(ToolCategory::Execute),
        "V2: missing raw command must fail closed to Execute"
    );

    // L-S3: Codex command lines relativize admitted workspace paths instead of masking to `[path]`.
    let ws_read = json!({"method":"item/completed","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":"ws_path_read","command":r"Get-Content -LiteralPath D:\repo\sample.py","cwd":r"D:\repo","status":"completed","commandActions":[{"type":"read","command":r"Get-Content -LiteralPath D:\repo\sample.py","path":r"D:\repo\sample.py"}],"aggregatedOutput":"","exitCode":0}}});
    let IngressDisposition::Events(ws_batch) = neg
        .ingest(&serde_json::to_vec(&ws_read).unwrap(), &RepoMapper)
        .unwrap()
    else {
        panic!("events ws_path_read");
    };
    let (_, ws_exec, _) = completed_tool(&ws_batch, "ws_path_read").expect("ws_path_read");
    assert!(
        matches!(
            ws_exec.detail.as_deref(),
            Some(ToolDetail::Execute { display_command: Some(c) })
                if c.as_str() == "Get-Content -LiteralPath sample.py"
        ) || ws_batch.iter().any(|ev| matches!(
            ev,
            IncomingEvent::Item {
                payload: NormalizedPayload::ToolCall { label, .. },
                ..
            } if label.as_str().contains("sample.py") && !label.as_str().contains("[path]")
        )),
        "L-S3: workspace file path in Codex Get-Content must stay readable, not [path]: {ws_batch:?}"
    );

    for actions in [json!([]), json!([{"type":"unknown","command":PUSH}])] {
        let id = format!("push{}", actions.as_array().unwrap().len());
        let push = json!({"method":"item/completed","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":id,"command":PUSH,"cwd":r"D:\repo","status":"completed","commandActions":actions}}});
        let IngressDisposition::Events(batch) = neg
            .ingest(&serde_json::to_vec(&push).unwrap(), &RepoMapper)
            .unwrap()
        else {
            panic!("events push");
        };
        let (_, push, _) = completed_tool(&batch, &id).expect("push");
        assert!(
            matches!(push.detail.as_deref(), Some(ToolDetail::Execute { display_command: Some(c) }) if c.as_str() == "git push -u origin main"),
            "{push:?}"
        );
    }

    // BB7: Codex background terminal listing excludes active foreground `commandExecution`
    // processIds while keeping true background processes (`tail -f`, backgrounded `npm run dev`).
    let fg_started = json!({"method":"item/started","params":{"threadId":"thread-par04","turnId":"turn-par04","item":{"type":"commandExecution","id":"fg_read","processId":"pid-fg","command":"Get-Content Cargo.toml","cwd":r"D:\repo","status":"inProgress"}}});
    let _ = neg
        .ingest(&serde_json::to_vec(&fg_started).unwrap(), &RepoMapper)
        .unwrap();
    let _req = neg
        .background_terminals(901, &sage_acp_core::TerminalAction::List)
        .expect("terminals list request");
    let list_reply = json!({
        "id": 901,
        "result": {
            "data": [
                {"processId": "pid-fg", "command": "Get-Content Cargo.toml"},
                {"processId": "pid-tail", "command": "tail -f server.log"},
                {"processId": "pid-dev", "command": "npm run dev"}
            ]
        }
    });
    let IngressDisposition::Terminals(Some(sage_acp_core::NativeRpcReply::BackgroundTerminals(
        terms,
    ))) = neg
        .ingest(&serde_json::to_vec(&list_reply).unwrap(), &RepoMapper)
        .unwrap()
    else {
        panic!("expected background terminals reply");
    };
    let handles: Vec<&str> = terms.iter().map(|t| t.handle.as_str()).collect();
    assert_eq!(
        handles,
        vec!["pid-tail", "pid-dev"],
        "BB7: active foreground processId must be excluded while read-only tail -f and npm run dev stay"
    );

    // FF1 + P3-4: Codex fork sends cwd + approvalPolicy + sandbox + ephemeral:false + lastTurnId (never beforeTurnId).
    let thread_id = RequiredText::new("threadId", "thread-par04").unwrap();
    let root = sage_binding_codex::NativeProjectRoot::new(
        sage_binding_codex::Platform::LinuxX86_64,
        "/repo".into(),
    )
    .expect("valid posix root");
    let fork_req =
        sage_binding_codex::OutgoingRequest::fork(902, &thread_id, Some(&root), Some("turn-abc"))
            .expect("codex mid-turn fork request");
    let fork_json: serde_json::Value = serde_json::from_slice(&fork_req.bytes).expect("fork json");
    assert_eq!(fork_json["method"], "thread/fork");
    assert_eq!(fork_json["params"]["ephemeral"], json!(false));
    assert_eq!(fork_json["params"]["excludeTurns"], json!(true));
    assert_eq!(fork_json["params"]["lastTurnId"], json!("turn-abc"));
    assert_eq!(fork_json["params"]["cwd"], json!("/repo"));
    assert!(fork_json["params"].get("beforeTurnId").is_none());
}

#[test]
fn each_reviewer_decision_is_one_plain_line_in_its_turn() {
    let mut adapter = live_adapter();
    let mut say = |method: &str, extra: serde_json::Value| {
        let mut message =
            json!({"method":method,"params":{"threadId":"thread-par04","turnId":"turn-par04"}});
        let params = message["params"].as_object_mut().unwrap();
        params.extend(extra.as_object().unwrap().clone());
        adapter
            .ingest(&serde_json::to_vec(&message).unwrap(), &RepoMapper)
            .unwrap()
    };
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
