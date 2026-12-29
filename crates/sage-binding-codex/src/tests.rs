use sage_test_support::test_diagnostics::capture_diagnostics;
use serde_json::{Map, Value, json};

use sage_acp_core::Prompt;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    codex_protocol::{PINNED_CODEX_VERSION, PINNED_PROTOCOL_IDENTITY, speaks_pinned_protocol},
    contract::{RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId},
    intent::{NormalizedPayload, user_input::UserInputAnswers},
    lifecycle::{ServerRequestState, TurnState},
    permissions::PermissionDecision,
};

use super::incoming::{IngressError, UNPROJECTED_DIAGNOSTIC};
use super::state::AdapterError;
use super::test_identity::{MANAGED_CODEX_HOME, user_agent, version_line};
use super::*;
use sage_acp_core::test_support::FixedMapper;

const MAPPER: FixedMapper = FixedMapper::new(r"C:\repo\src\lib.rs", "root-one", "src/lib.rs");
const COMMAND: &str = "item/commandExecution/requestApproval";
const FILES: &str = "item/fileChange/requestApproval";

pub(super) fn adapter() -> CodexAdapter {
    CodexAdapter::for_test(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-one").unwrap(),
    )
}

fn feed(adapter: &mut CodexAdapter, frame: &Value) -> Result<IngressDisposition, AdapterError> {
    adapter.ingest(&serde_json::to_vec(frame).unwrap(), &MAPPER)
}

#[track_caller]
pub(super) fn ingest(adapter: &mut CodexAdapter, frame: &Value) -> IngressDisposition {
    feed(adapter, frame).unwrap_or_else(|error| panic!("{frame} ended the session: {error}"))
}

#[track_caller]
pub(super) fn events(adapter: &mut CodexAdapter, frame: &Value) -> Vec<IncomingEvent> {
    let IngressDisposition::Events(events) = ingest(adapter, frame) else {
        panic!("{frame} must produce events")
    };
    events
}

#[track_caller]
pub(super) fn asked(adapter: &mut CodexAdapter, frame: &Value) -> NormalizedPayload {
    let events = events(adapter, frame);
    let [IncomingEvent::Permission { payload, .. }] = events.as_slice() else {
        panic!("{frame} must wait for the user, got {events:?}")
    };
    payload.clone()
}

#[track_caller]
pub(super) fn answered_at_once(adapter: &mut CodexAdapter, frame: &Value) -> Value {
    let events = events(adapter, frame);
    let [IncomingEvent::HostToolReply { bytes }] = events.as_slice() else {
        panic!("{frame} must be answered once, got {events:?}")
    };
    serde_json::from_slice(bytes).unwrap()
}

#[track_caller]
pub(super) fn decide(
    adapter: &mut CodexAdapter,
    request_id: &str,
    decision: &PermissionDecision,
) -> Value {
    let (_, bytes, _) = adapter
        .resolve_pending_permission(request_id, decision)
        .unwrap()
        .expect("a decision has a reply");
    serde_json::from_slice(&bytes).unwrap()
}

pub(super) fn answers(value: Value) -> PermissionDecision {
    PermissionDecision::Answer(serde_json::from_value::<UserInputAnswers>(value).unwrap())
}

#[track_caller]
pub(super) fn withdrawn_by_codex(adapter: &mut CodexAdapter, request_id: Value) {
    let resolved = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-1","requestId":request_id
    }});
    let events = events(adapter, &resolved);
    assert!(
        matches!(
            events.as_slice(),
            [IncomingEvent::PermissionResolved {
                state: ServerRequestState::Cancelled,
                ..
            }]
        ),
        "{events:?}"
    );
}

fn negotiate(adapter: &mut CodexAdapter) {
    adapter.initialize(900).unwrap();
    let identity = json!({"id":900,"result":{
        "userAgent":user_agent("sage", "unknown"),"codexHome":MANAGED_CODEX_HOME,
        "platformFamily":"windows","platformOs":"windows"
    }});
    ingest(adapter, &identity);
    adapter.initialized().unwrap();
}

pub(super) fn ready(adapter: &mut CodexAdapter) {
    negotiate(adapter);
    let root = adapter.project_root(r"C:\repo".into()).unwrap();
    adapter.start(1, &root, None).unwrap();
    ingest(
        adapter,
        &json!({"id":1,"result":{"thread":{"id":"thread-1"}}}),
    );
}

fn prompt(
    adapter: &mut CodexAdapter,
    request_id: u64,
    access: SessionAccessMode,
) -> Result<OutgoingRequest, AdapterError> {
    let client = RequiredText::new("client", format!("client-{request_id}")).unwrap();
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    adapter.prompt_with_access_mode(request_id, &prompt, &client, access)
}

fn turn_started(turn: &str) -> Value {
    json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":turn,"status":"inProgress"}
    }})
}

pub(super) fn turn_completed(turn: &str, status: &str) -> Value {
    json!({"method":"turn/completed","params":{
        "threadId":"thread-1","turn":{"id":turn,"status":status}
    }})
}

pub(super) fn run_turn(adapter: &mut CodexAdapter, access: SessionAccessMode) {
    prompt(adapter, 2, access).unwrap();
    ingest(adapter, &json!({"id":2,"result":{"turn":{"id":"turn-1"}}}));
    ingest(adapter, &turn_started("turn-1"));
}

pub(super) fn live() -> CodexAdapter {
    let mut adapter = adapter();
    ready(&mut adapter);
    run_turn(&mut adapter, SessionAccessMode::ReadOnly);
    adapter
}

#[test]
fn saved_chats_are_readable_from_the_pinned_or_an_observed_build_at_or_above_the_floor() {
    for (identity, admitted) in [
        (PINNED_PROTOCOL_IDENTITY, true),
        ("codex-app-server-observed-0.175.0", true),
        ("codex-app-server-0.146.0-d3992fec", false),
        ("codex-app-server-observed-0.166.9", false),
        ("codex-app-server-observed-0.167.0-rc.1", false),
    ] {
        assert_eq!(speaks_pinned_protocol(identity), admitted, "{identity}");
    }
}

#[test]
fn a_read_only_chat_starts_resumes_and_prompts_without_write_or_network_access() {
    let mut candidate = adapter();
    negotiate(&mut candidate);
    let root = candidate.project_root(r"C:\repo".into()).unwrap();
    let start = candidate.start(1, &root, None).unwrap();
    let start: Value = serde_json::from_slice(&start.bytes).unwrap();
    let thread = RequiredText::new("thread", "thread-resume").unwrap();
    let mut resumed = adapter();
    negotiate(&mut resumed);
    let resume = resumed.resume(3, &thread, &root, None).unwrap();
    let resume: Value = serde_json::from_slice(&resume.bytes).unwrap();
    for (method, wire) in [("thread/start", &start), ("thread/resume", &resume)] {
        assert_eq!(wire["method"], method);
        assert_eq!(wire["params"]["approvalPolicy"], "on-request", "{method}");
        assert_eq!(wire["params"]["sandbox"], "read-only", "{method}");
    }
    assert_eq!(start["params"]["ephemeral"], false);
    let tools = start["params"]["dynamicTools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "sage_browse");

    ingest(
        &mut candidate,
        &json!({"id":1,"result":{"thread":{"id":"thread-1"}}}),
    );
    let turn = prompt(&mut candidate, 2, SessionAccessMode::ReadOnly).unwrap();
    let turn: Value = serde_json::from_slice(&turn.bytes).unwrap();
    assert_eq!(turn["params"]["approvalPolicy"], "on-request");
    assert_eq!(
        turn["params"]["sandboxPolicy"],
        json!({"type":"readOnly","networkAccess":false})
    );
    for path in [r"repo", r"C:\repo\bad:name"] {
        assert!(candidate.project_root(path.into()).is_err(), "{path}");
    }
}

#[test]
fn an_observed_codex_must_name_the_admitted_build_and_an_absolute_home() {
    let pinned = PINNED_CODEX_VERSION;
    let accepted = |user_agent: String, home: Option<&str>| {
        let mut result = Map::from_iter([("userAgent".to_owned(), json!(user_agent))]);
        if let Some(home) = home {
            result.insert("codexHome".into(), json!(home));
        }
        super::state::capabilities::valid_initialize_result(
            &result,
            &version_line("codex-cli"),
            "",
            super::state::capabilities::InitializeIdentity::Observed,
        )
    };
    let home = Some("/home/username/.codex");
    assert!(accepted(user_agent("sage", "dumb"), home));
    for refused in [
        "Codex Desktop/0.146.0 (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)".to_owned(),
        format!("/{pinned} (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)"),
        format!("Codex Desktop {pinned} (Windows 10.0.26200; x86_64)"),
        format!("codex_cli_rs/{pinned} (Mac OS 15.1.0; arm64)\nforged"),
        format!("codex_cli_rs/{pinned}.5 (Mac OS 15.1.0; arm64)"),
        format!("codex_cli_rs/{pinned}-alpha (Mac OS 15.1.0; arm64)"),
    ] {
        assert!(!accepted(refused.clone(), home), "accepted {refused:?}");
    }
    for home in [Some(".codex"), None] {
        assert!(!accepted(user_agent("sage", "dumb"), home), "{home:?}");
    }
}

#[test]
fn a_finished_turn_ignores_repeats_and_refuses_contradictions() {
    let mut adapter = adapter();
    ready(&mut adapter);
    prompt(&mut adapter, 2, SessionAccessMode::ReadOnly).unwrap();
    let frames: Vec<Value> = serde_json::from_slice(include_bytes!(
        "../../../tests/testdata/acp/codex/pinned-events.json"
    ))
    .unwrap();
    for frame in &frames {
        ingest(&mut adapter, frame);
    }
    assert_eq!(
        ingest(&mut adapter, &frames[3]),
        IngressDisposition::DuplicateTerminal
    );
    for (method, extra) in [
        (
            "item/agentMessage/delta",
            json!({"itemId":"item-1","delta":"late"}),
        ),
        (
            "item/started",
            json!({"item":{"type":"agentMessage","id":"late-item","text":"late"}}),
        ),
    ] {
        assert_eq!(
            ingest(&mut adapter, &turn_frame(method, extra)),
            IngressDisposition::IgnoredLate,
            "{method}"
        );
    }

    let mut adapter = live();
    assert!(feed(&mut adapter, &turn_started("turn-2")).is_err());
    ingest(&mut adapter, &turn_completed("turn-1", "completed"));
    assert!(feed(&mut adapter, &turn_completed("turn-1", "failed")).is_err());
    let mut foreign = turn_frame(
        "item/started",
        json!({"item":{"type":"agentMessage","id":"item","text":"x"}}),
    );
    foreign["params"]["threadId"] = json!("foreign");
    assert!(feed(&mut adapter, &foreign).is_err());
}

pub(super) fn turn_frame(method: &str, extra: Value) -> Value {
    let mut frame = json!({"method":method,"params":{"threadId":"thread-1","turnId":"turn-1"}});
    let params = frame["params"].as_object_mut().unwrap();
    params.extend(extra.as_object().unwrap().clone());
    frame
}

pub(super) fn server_request(id: Value, method: &str, extra: Value) -> Value {
    let mut request = turn_frame(method, extra);
    request["id"] = id;
    request
}

fn approval_card(adapter: &mut CodexAdapter, id: &str, method: &str, extra: Value) -> Value {
    let mut request = server_request(json!(id), method, json!({"itemId":"item-1"}));
    let params = request["params"].as_object_mut().unwrap();
    params.extend(extra.as_object().unwrap().clone());
    serde_json::to_value(asked(adapter, &request)).unwrap()["payload"].clone()
}

#[test]
fn a_reused_request_id_cannot_change_what_was_asked() {
    let mut adapter = live();
    let request = server_request(
        json!("approval-1"),
        COMMAND,
        json!({"itemId":"item-1","command":"ls"}),
    );
    asked(&mut adapter, &request);
    assert_eq!(
        ingest(&mut adapter, &request),
        IngressDisposition::DuplicateServerRequest { denial: None }
    );
    let conflicting = server_request(json!("approval-1"), FILES, json!({"itemId":"item-2"}));
    assert!(matches!(
        feed(&mut adapter, &conflicting),
        Err(AdapterError::Ingress(
            IngressError::PermissionTeardownRequired
        ))
    ));
    let stale = json!({"id":51,"method":FILES,"params":{
        "threadId":"thread-1","turnId":"turn-absent","itemId":"item-1"
    }});
    assert!(feed(&mut live(), &stale).is_err());
}

fn helper_started() -> Value {
    turn_frame(
        "item/completed",
        json!({"item":{
            "type":"subAgentActivity","id":"spawn-1","agentThreadId":"thread-2",
            "agentPath":"/root/worker","kind":"started"
        }}),
    )
}

#[test]
fn an_approval_shows_what_it_allows_and_never_offers_a_lasting_rule() {
    let session = PermissionDecision::AllowAlways(Some(SafeText::new("scope", "session").unwrap()));
    let mut adapter = live();
    let listing = json!({"command":"/bin/bash -lc 'cat a.txt | head'","commandActions":[{"type":"read","command":"cat a.txt"}],
        "networkApprovalContext":{"host":"example.com","protocol":"https"}});
    let card = approval_card(&mut adapter, "listing", COMMAND, listing);
    assert_eq!(
        card["summary"],
        "cat a.txt | head\n(network: https example.com)"
    );
    let future = json!({"command":"ls","availableDecisions":["futureDecision",42]});
    let card = approval_card(&mut adapter, "future", COMMAND, future);
    assert_eq!(card["offeredOptionKinds"], json!(["reject_once"]));

    adapter.refuse_edits_for_test();
    let script = "Remove-Item old.txt; npm install";
    let command = json!({
        "command":format!("\"C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -Command '{script}'"),
        "commandActions":[{"type":"unknown","command":script}],
        "proposedExecpolicyAmendment":["npm","install"],
        "availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["npm","install"]}},"cancel"]
    });
    let card = approval_card(&mut adapter, "command", COMMAND, command);
    assert_eq!(
        card["summary"],
        format!("{script}\n(runs without a sandbox)")
    );
    assert_eq!(
        card["offeredOptionKinds"],
        json!(["allow_once", "allow_always", "reject_once"])
    );
    let same_command =
        json!([{"id":"session","label":"Yes, and don't ask again for this command this session"}]);
    assert_eq!(card["alwaysAllowScopes"], same_command);
    let reply = decide(&mut adapter, "string:command", &session);
    assert_eq!(reply["result"], json!({"decision":"acceptForSession"}));

    let system = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    for (shell, quoted, shown) in [
        (
            system,
            r#""Get-Content '.\\a.txt'""#,
            r"Get-Content '.\a.txt'",
        ),
        (system, "Get-Date", "Get-Date"),
        (
            r"D:\tools\powershell.exe",
            "ls",
            r#""D:\tools\powershell.exe" -Command ls"#,
        ),
    ] {
        let read = json!({"command":format!("\"{shell}\" -Command {quoted}"),
            "commandActions":[{"type":"read","command":"cat"}]});
        let card = approval_card(&mut adapter, shown, COMMAND, read);
        let summary = format!("{shown}\n(runs without a sandbox)");
        assert_eq!(card["summary"], summary);
    }
    for (id, extra) in [
        (
            "more-access",
            json!({"command":script,"additionalPermissions":{"network":{"enabled":true}}}),
        ),
        (
            "hidden-folder",
            json!({"command":"rm -rf data","cwd":r"\\server\share\project"}),
        ),
    ] {
        let card = approval_card(&mut adapter, id, COMMAND, extra);
        assert_eq!(
            card["summary"], "command cannot be displayed safely",
            "{id}"
        );
    }

    let card = approval_card(&mut adapter, "unknown-files", FILES, json!({}));
    assert_eq!(card["summary"], "command cannot be displayed safely");
    let started = json!({"item":{"id":"item-1","type":"fileChange","status":"inProgress","changes":[
        {"path":"C:\\elsewhere\\new.txt","kind":{"type":"add"},"diff":"hello"},
        {"path":"C:\\elsewhere\\old.txt","kind":{"type":"update","move_path":"C:\\elsewhere\\moved.txt"},"diff":"@@ -1,2 +1,2 @@\n kept\n-before\n+token=hunter2hunter2\n"},
        {"path":"C:\\elsewhere\\gone.txt","kind":{"type":"delete"},"diff":""}
    ]}});
    ingest(&mut adapter, &turn_frame("item/started", started));
    let card = approval_card(&mut adapter, "files", FILES, json!({}));
    assert_eq!(
        card["summary"],
        "Create C:\\elsewhere\\new.txt\n+hello\nMove C:\\elsewhere\\old.txt to C:\\elsewhere\\moved.txt\n kept\n-before\n+[redacted]\nDelete C:\\elsewhere\\gone.txt"
    );
    assert_eq!(
        card["alwaysAllowScopes"],
        json!([{"id":"session","label":"Yes, and don't ask again for these files this session"}])
    );
    let reply = decide(&mut adapter, "string:files", &session);
    assert_eq!(reply["result"], json!({"decision":"acceptForSession"}));
}

#[test]
fn a_helper_agent_asks_through_its_parent_and_a_stranger_is_declined() {
    let mut adapter = live();
    let asks = json!({"threadId":"thread-2","turnId":"turn-9","itemId":"item-9","command":"ls"});
    assert_eq!(
        answered_at_once(
            &mut adapter,
            &server_request(json!("stranger"), COMMAND, asks.clone())
        ),
        json!({"id":"stranger","result":{"decision":"decline"}})
    );
    ingest(&mut adapter, &helper_started());
    let card = approval_card(&mut adapter, "helper", COMMAND, asks.clone());
    assert_eq!(card["summary"], "ls");
    assert_eq!(card["reason"], "A helper agent asks.");
    assert_eq!(
        decide(
            &mut adapter,
            "string:helper",
            &PermissionDecision::ALLOW_ALWAYS
        ),
        json!({"id":"helper","result":{"decision":"acceptForSession"}})
    );
    let helper = json!({"threadId":"thread-2","turnId":"turn-9"});
    let mut patch = helper.clone();
    patch["item"] = json!({"id":"item-1","type":"fileChange","status":"inProgress","changes":[
        {"path":"C:\\elsewhere\\helper.txt","kind":{"type":"add"},"diff":"hello"}
    ]});
    ingest(&mut adapter, &turn_frame("item/started", patch));
    let card = approval_card(&mut adapter, "helper-files", FILES, helper);
    assert_eq!(card["summary"], "Create C:\\elsewhere\\helper.txt\n+hello");
    let withdrawn = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-2","requestId":"helper-files"
    }});
    assert!(matches!(
        events(&mut adapter, &withdrawn)[..],
        [IncomingEvent::PermissionResolved { .. }]
    ));

    approval_card(&mut adapter, "helper-late", COMMAND, asks);
    let ended = events(&mut adapter, &turn_completed("turn-1", "completed"));
    let [
        IncomingEvent::PermissionResolved { .. },
        IncomingEvent::HostToolReply { bytes },
        IncomingEvent::Turn {
            state: TurnState::Completed,
            ..
        },
    ] = &ended[..]
    else {
        panic!("the question is withdrawn before the turn completes: {ended:?}")
    };
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap(),
        json!({"id":"helper-late","result":{"decision":"decline"}})
    );
    let late = json!({"method":"serverRequest/resolved","params":{
        "threadId":"thread-2","requestId":"helper-late"
    }});
    assert_eq!(ingest(&mut adapter, &late), IngressDisposition::IgnoredLate);
}

#[test]
fn an_approval_card_never_shows_a_secret_of_its_command() {
    let mut adapter = live();
    for command in [
        "API_KEY=hunter2",
        "--auth-token=abc123",
        "--password abc123",
        "Bearer abc123",
        "ghp_abc123",
        "https://user:pass@example.com/",
        "$env:API_KEY='hunter2'",
        "Get-\u{202e}Content",
    ] {
        let card = approval_card(&mut adapter, command, COMMAND, json!({"command":command}));
        let shown = card.to_string();
        assert!(
            !["hunter2", "abc123", "user:pass", "\u{202e}"]
                .iter()
                .any(|private| shown.contains(private)),
            "{command}: {shown}"
        );
    }
}

#[test]
fn requests_past_the_open_card_limit_are_declined() {
    let mut adapter = live();
    for index in 0..sage_core::limits::LIMITS.queues.server_requests_per_session {
        approval_card(&mut adapter, &format!("open-{index}"), COMMAND, json!({}));
    }
    let over = server_request(json!("over"), COMMAND, json!({"itemId":"item-over"}));
    let IngressDisposition::AutoDeclineServerRequest { bytes } = ingest(&mut adapter, &over) else {
        panic!("one more request must be declined")
    };
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply, json!({"id":"over","result":{"decision":"decline"}}));
}

#[test]
fn a_foreign_file_and_an_unknown_notification_keep_their_place_and_contents_private() {
    let mut adapter = live();
    let unknown = json!({"method":"`C:\\Users\\private\\method`","params":{}});
    let (disposition, captured) = capture_diagnostics(|| ingest(&mut adapter, &unknown));
    assert_eq!(disposition, IngressDisposition::IgnoredLate);
    assert!(captured.contains(UNPROJECTED_DIAGNOSTIC));
    assert!(captured.contains("[path]"));
    assert!(!captured.contains("private"));

    let file = json!({"item":{"type":"fileChange","id":"file-1","status":"completed","changes":[
        {"path":"C:\\foreign\\x.rs","kind":{"type":"update"},"diff":"secret"}
    ]}});
    let events = events(&mut adapter, &turn_frame("item/completed", file));
    let [
        IncomingEvent::Item { payload: tool, .. },
        IncomingEvent::Item { payload: diff, .. },
    ] = &events[..]
    else {
        panic!("a tool row and its diff, got {events:?}")
    };
    let stored = serde_json::to_value(diff).unwrap();
    let resource = json!({"kind":"unavailable","reason":"foreign","label":"Path is outside the active project roots"});
    assert_eq!(
        stored["payload"]["resource"], resource,
        "an older Sage reads it"
    );
    let summary = stored["payload"]["summary"].as_str().unwrap();
    assert!(summary.starts_with("Edited x.rs\n"), "{summary}");
    for payload in [tool, diff] {
        let shown = serde_json::to_string(payload).unwrap();
        assert!(shown.contains("\"foreign\""), "{shown}");
        assert!(
            !shown.contains("secret") && !shown.contains("C:"),
            "{shown}"
        );
    }
}

#[test]
fn a_turn_in_another_access_mode_than_asked_is_refused() {
    use sage_domain::harness::HarnessCharacterisation::NewerThanTested;

    let mut adapter = adapter();
    ready(&mut adapter);
    adapter.observe_build_for_test("codex-cli 0.175.0", NewerThanTested);
    run_turn(&mut adapter, SessionAccessMode::WorkspaceWrite);
    ingest(&mut adapter, &turn_completed("turn-1", "completed"));
    prompt(&mut adapter, 3, SessionAccessMode::ReadOnly).unwrap();
    assert!(matches!(
        feed(&mut adapter, &turn_started("uncorrelated-turn")),
        Err(AdapterError::Ingress(IngressError::TurnAccessRefused))
    ));
}

#[test]
fn a_chat_says_once_that_codex_refuses_edits_when_workspace_edits_starts() {
    use SessionAccessMode::{ReadOnly, WorkspaceWrite};

    let mut adapter = adapter();
    ready(&mut adapter);
    adapter.refuse_edits_for_test();
    for (id, access, says_so) in [
        (2, ReadOnly, false),
        (3, WorkspaceWrite, true),
        (4, WorkspaceWrite, false),
    ] {
        let turn = format!("turn-{id}");
        prompt(&mut adapter, id, access).unwrap();
        ingest(
            &mut adapter,
            &json!({"id":id,"result":{"turn":{"id":turn,"status":"inProgress"}}}),
        );
        let started = ingest(&mut adapter, &turn_started(&turn));
        assert_eq!(
            format!("{started:?}").contains(sage_acp_core::CODEX_REFUSES_EDITS),
            says_so,
            "{turn}"
        );
        ingest(&mut adapter, &turn_completed(&turn, "completed"));
    }
}

#[test]
fn auto_accept_edits_accepts_only_edits_inside_the_project() {
    let inside = MAPPER.native_path;
    let outside = r"C:\elsewhere\x.rs";
    let accept_edits = SessionAccessMode::AcceptEdits;
    for (access, path, moved, extra, accepted) in [
        (accept_edits, inside, None, json!({}), true),
        (accept_edits, outside, None, json!({}), false),
        (accept_edits, inside, Some(outside), json!({}), false),
        (
            accept_edits,
            inside,
            None,
            json!({"grantRoot":r"C:\repo"}),
            false,
        ),
        (SessionAccessMode::Ask, inside, None, json!({}), false),
    ] {
        let mut adapter = adapter();
        ready(&mut adapter);
        adapter.refuse_edits_for_test();
        run_turn(&mut adapter, access);
        let started = json!({"item":{"id":"item-1","type":"fileChange","status":"inProgress","changes":[
            {"path":path,"kind":{"type":"update","move_path":moved},"diff":"@@ -1 +1 @@\n-a\n+b\n"}
        ]}});
        ingest(&mut adapter, &turn_frame("item/started", started));
        if accepted {
            let asks = server_request(json!("edit"), FILES, json!({"itemId":"item-1"}));
            let reply = answered_at_once(&mut adapter, &asks);
            assert_eq!(reply["result"], json!({"decision":"accept"}));
        } else {
            approval_card(&mut adapter, "edit", FILES, extra);
        }
    }

    let mut adapter = adapter();
    ready(&mut adapter);
    adapter.refuse_edits_for_test();
    run_turn(&mut adapter, accept_edits);
    let changes =
        |path| json!([{"path":path,"kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-a\n+b\n"}]);
    let started = json!({"item":{"id":"item-1","type":"fileChange","status":"inProgress",
        "changes":changes(inside)}});
    ingest(&mut adapter, &turn_frame("item/started", started));
    let patched = json!({"itemId":"item-1","changes":changes(outside)});
    let patched = turn_frame("item/fileChange/patchUpdated", patched);
    feed(&mut adapter, &patched).unwrap();
    approval_card(&mut adapter, "edit", FILES, json!({}));
}

#[test]
fn a_browse_tool_under_another_name_fails_closed() {
    for tool in ["_sage/browse", "sage.browse"] {
        let arguments = json!({"url":"http://127.0.0.1:43124/proof"});
        let call = server_request(
            json!("alias"),
            "item/tool/call",
            json!({"callId":"call","tool":tool,"arguments":arguments}),
        );
        let item = turn_frame(
            "item/started",
            json!({"item":{"id":"item","type":"dynamicToolCall","tool":tool,
                "arguments":arguments,"status":"inProgress"}}),
        );
        for frame in [call, item] {
            assert!(
                matches!(
                    feed(&mut live(), &frame),
                    Err(AdapterError::Ingress(
                        IngressError::UnsupportedServerRequest
                    ))
                ),
                "{frame}"
            );
        }
    }
}
