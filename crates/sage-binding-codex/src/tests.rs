use sage_test_support::test_diagnostics::capture_diagnostics;
use serde_json::{Map, Value, json};

use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::NormalizedPayload,
    lifecycle::ServerRequestState,
};

use super::incoming::{ItemUpdateMode, UNPROJECTED_DIAGNOSTIC};
use super::test_identity::{MANAGED_CODEX_HOME, user_agent, version_line};
use super::*;
use super::{incoming::IngressError, state::AdapterError};
use sage_acp_core::test_support::FixedMapper;
use sage_acp_protocol::codex_protocol::{PINNED_CODEX_VERSION, PINNED_PROTOCOL_IDENTITY};

const MAPPER: FixedMapper = FixedMapper::new(r"C:\repo\src\lib.rs", "root-one", "src/lib.rs");

trait Feed {
    fn raw(&mut self, bytes: &[u8]) -> Result<IngressDisposition, AdapterError>;

    fn feed(&mut self, value: &Value) -> Result<IngressDisposition, AdapterError> {
        self.raw(&serde_json::to_vec(value).unwrap())
    }

    #[track_caller]
    fn raw_ok(&mut self, bytes: &[u8]) -> IngressDisposition {
        self.raw(bytes).unwrap()
    }

    #[track_caller]
    fn feed_ok(&mut self, value: &Value) -> IngressDisposition {
        self.feed(value).unwrap()
    }
}

impl Feed for CodexAdapter {
    fn raw(&mut self, bytes: &[u8]) -> Result<IngressDisposition, AdapterError> {
        self.ingest(bytes, &MAPPER)
    }
}

#[track_caller]
fn events(disposition: IngressDisposition) -> Vec<IncomingEvent> {
    let IngressDisposition::Events(events) = disposition else {
        panic!("expected events, got {disposition:?}")
    };
    events
}

#[test]
fn the_protocol_identity_names_the_pinned_version_and_schema_prefix() {
    assert!(CODEX_SCHEMA_SHA256.starts_with(sage_acp_protocol::pinned_schema_prefix!()));
    assert_eq!(
        PINNED_PROTOCOL_IDENTITY,
        format!(
            "codex-app-server-{PINNED_CODEX_VERSION}-{}",
            &CODEX_SCHEMA_SHA256[..8]
        )
    );
}

#[test]
fn native_service_gates_admit_managed_pin_and_observed_builds_at_or_above_floor() {
    assert!(sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
        PINNED_PROTOCOL_IDENTITY
    ));
    assert!(sage_acp_protocol::codex_protocol::speaks_pinned_protocol(
        sage_acp_protocol::codex_protocol::OBSERVED_PROTOCOL_IDENTITY
    ));
    let (major, rest) = PINNED_CODEX_VERSION.split_once('.').unwrap();
    let minor: u64 = rest.split_once('.').unwrap().0.parse().unwrap();
    let next_minor = format!("{major}.{}.0", minor + 1);
    for admitted in [
        format!("codex-app-server-observed-{next_minor}"),
        "codex-app-server-observed-0.175.0".to_owned(),
    ] {
        assert!(
            sage_acp_protocol::codex_protocol::speaks_pinned_protocol(&admitted),
            "{admitted}"
        );
    }
    for unknown in [
        "codex-app-server-0.146.0-d3992fec".to_owned(),
        "codex-app-server-observed-0.146.0".to_owned(),
        "codex-app-server-observed-0.166.9".to_owned(),
        "codex-app-server-observed-0.167.0-rc.1".to_owned(),
        format!("codex-app-server-{PINNED_CODEX_VERSION}-unknown"),
    ] {
        assert!(
            !sage_acp_protocol::codex_protocol::speaks_pinned_protocol(&unknown),
            "{unknown}"
        );
    }
}

fn adapter() -> CodexAdapter {
    CodexAdapter::for_test(
        [7; 32],
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-one").unwrap(),
    )
}

fn initialize_result(id: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "id": id,
        "result": {
            "userAgent": user_agent("sage", "unknown"),
            "codexHome": MANAGED_CODEX_HOME,
            "platformFamily": "windows",
            "platformOs": "windows"
        }
    }))
    .unwrap()
}

fn negotiate(adapter: &mut CodexAdapter) {
    let request = adapter.initialize(900).unwrap();
    assert!(!request.bytes.ends_with(b"\n"));
    let events = events(adapter.raw_ok(&initialize_result(900)));
    assert!(matches!(events[0], IncomingEvent::Initialized { .. }));
    assert!(!adapter.initialized().unwrap().ends_with(b"\n"));
}

fn ready(adapter: &mut CodexAdapter) {
    negotiate(adapter);
    adapter
        .start(1, &adapter.project_root(r"C:\repo".into()).unwrap(), None)
        .unwrap();
    let response = br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#;
    assert!(matches!(
        adapter.raw_ok(response),
        IngressDisposition::Events(_)
    ));
}

fn arm_turn(adapter: &mut CodexAdapter, request_id: u64, client_id: &str) {
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    let client = RequiredText::new("client", client_id).unwrap();
    adapter.prompt(request_id, &prompt, &client).unwrap();
}

#[test]
fn pinned_codex_uses_captured_read_only_spellings_per_request_shape() {
    let mut candidate = adapter();
    negotiate(&mut candidate);
    let root = candidate.project_root(r"C:\repo".into()).unwrap();
    let start = candidate.start(1, &root, None).unwrap();
    let value: Value = serde_json::from_slice(&start.bytes).unwrap();
    assert_eq!(value["method"], "thread/start");
    assert_eq!(value["params"]["sandbox"], "read-only");
    assert_eq!(value["params"]["approvalPolicy"], "on-request");
    assert_eq!(value["params"]["ephemeral"], false);
    assert!(value["params"].get("runtimeWorkspaceRoots").is_none());
    assert_eq!(
        value["params"]["dynamicTools"],
        json!([{
            "type": "function",
            "name": "sage_browse",
            "description": "Open a Sage Preview URL. Only loopback HTTP(S) URLs with an explicit port are allowed.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["url"],
                "properties": {"url": {"type": "string", "maxLength": 2048}}
            }
        }])
    );
    assert!(value.to_string().contains("sage_browse"));
    assert!(!value.to_string().contains("sage.read_text"));
    assert!(!value.to_string().contains("sage.apply_file"));
    candidate.raw_ok(br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#);
    let prompt = Prompt::new("prompt", "inspect").unwrap();
    let client = RequiredText::new("client", "client-read-only").unwrap();
    let turn = candidate.prompt(2, &prompt, &client).unwrap();
    let turn: Value = serde_json::from_slice(&turn.bytes).unwrap();
    assert_eq!(turn["params"]["approvalPolicy"], "on-request");
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "readOnly");
    assert_eq!(turn["params"]["sandboxPolicy"]["networkAccess"], false);

    let mut resume_adapter = adapter();
    negotiate(&mut resume_adapter);
    let thread = RequiredText::new("thread", "thread-resume").unwrap();
    let resume = resume_adapter.resume(3, &thread, &root, None).unwrap();
    let resume: Value = serde_json::from_slice(&resume.bytes).unwrap();
    assert_eq!(resume["params"]["approvalPolicy"], "on-request");
    assert_eq!(resume["params"]["sandbox"], "read-only");
    let caps = candidate.effective_capabilities().unwrap();
    assert!(caps.new_session && caps.resume_session && caps.prompt && caps.cancel);
    assert!(caps.multi_root_extension_schema_id.is_none());
    assert!(caps.rewind.fork_at && caps.active_turn_steer);
    assert!(candidate.project_root(r"repo".into()).is_err());
    assert!(candidate.project_root(r"C:\repo\bad:name".into()).is_err());
}

#[test]
fn pinned_codex_admits_ask_and_workspace_write_before_turn_start() {
    for mode in [
        sage_acp_protocol::access_mode::SessionAccessMode::Ask,
        sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite,
    ] {
        let mut candidate = adapter();
        negotiate(&mut candidate);
        let root = candidate.project_root(r"C:\repo".into()).unwrap();
        candidate.start(1, &root, None).unwrap();
        candidate.raw_ok(br#"{"id":1,"result":{"thread":{"id":"thread-1"}}}"#);
        let result = candidate.prompt_with_access_mode(
            2,
            &Prompt::new("prompt", "inspect").unwrap(),
            &RequiredText::new("client", "client-access-mode").unwrap(),
            mode,
        );
        let request = result.unwrap();
        let wire: Value = serde_json::from_slice(&request.bytes).unwrap();
        assert_eq!(wire["method"], "turn/start");
        assert_eq!(wire["params"]["sandboxPolicy"]["networkAccess"], false);
        assert_eq!(
            wire["params"]["approvalPolicy"],
            if mode == sage_acp_protocol::access_mode::SessionAccessMode::Ask {
                crate::turn_policy::ASK_APPROVAL.wire()
            } else {
                json!("never")
            }
        );
    }
}

#[test]
fn request_ledger_is_bounded_and_rejects_duplicate_ids() {
    let mut adapter = adapter();
    negotiate(&mut adapter);
    adapter.models(1, None).unwrap();
    assert!(adapter.models(1, None).is_err());
    for id in 2..=16 {
        adapter.models(id, None).unwrap();
    }
    assert!(adapter.models(17, None).is_err());
}

fn observed_initialize(user_agent: &str) -> Map<String, Value> {
    Map::from_iter([
        ("userAgent".into(), json!(user_agent)),
        ("codexHome".into(), json!("/home/username/.codex")),
    ])
}

fn observed_initialize_accepted(result: &Map<String, Value>) -> bool {
    super::state::capabilities::valid_initialize_result(
        result,
        &version_line("codex-cli"),
        "",
        super::state::capabilities::InitializeIdentity::Observed,
    )
}

#[test]
fn an_observed_codex_user_agent_must_name_the_admitted_build() {
    let pinned = PINNED_CODEX_VERSION;
    for refused in [
        "Codex Desktop/0.146.0 (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)".to_owned(),
        format!("/{pinned} (Windows 10.0.26200; x86_64) dumb (sage; 0.1.0)"),
        format!("Codex Desktop {pinned} (Windows 10.0.26200; x86_64)"),
        "codex_cli_rs/unknown (Mac OS 15.1.0; arm64)".to_owned(),
        format!("codex_cli_rs/{pinned} (Mac OS 15.1.0; arm64)\nforged"),
        format!("codex_cli_rs/{pinned}.5 (Mac OS 15.1.0; arm64)"),
        format!("codex_cli_rs/{pinned}-alpha (Mac OS 15.1.0; arm64)"),
        String::new(),
    ] {
        assert!(
            !observed_initialize_accepted(&observed_initialize(&refused)),
            "accepted {refused:?}"
        );
    }
    let mut relative_home = observed_initialize(&user_agent("sage", "dumb"));
    relative_home.insert("codexHome".into(), json!(".codex"));
    assert!(!observed_initialize_accepted(&relative_home));
    let mut missing_home = observed_initialize(&user_agent("sage", "dumb"));
    missing_home.remove("codexHome");
    assert!(!observed_initialize_accepted(&missing_home));
}

#[test]
fn only_one_turn_start_can_be_pending_or_active_and_failed_egress_rolls_back() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-one");
    let prompt = Prompt::new("prompt", "second").unwrap();
    let client = RequiredText::new("client", "client-two").unwrap();
    assert!(matches!(
        adapter.prompt(3, &prompt, &client),
        Err(AdapterError::TurnAlreadyActive)
    ));
    adapter.reject_before_write(2).unwrap();
    adapter.prompt(3, &prompt, &client).unwrap();

    let started = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter.feed_ok(&started);
    assert!(matches!(
        adapter.prompt(4, &prompt, &client),
        Err(AdapterError::TurnAlreadyActive)
    ));
}

#[test]
fn pinned_lifecycle_stream_normalizes_and_late_delta_is_ignored() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-fixture");
    let frames: Vec<Value> = serde_json::from_slice(include_bytes!(
        "../../../tests/testdata/acp/codex/pinned-events.json"
    ))
    .unwrap();
    for frame in &frames {
        let encoded = serde_json::to_vec(frame).unwrap();
        adapter.raw_ok(&encoded);
    }
    let duplicate = serde_json::to_vec(&frames[3]).unwrap();
    assert_eq!(
        adapter.raw_ok(&duplicate),
        IngressDisposition::DuplicateTerminal
    );
    let late = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":"late"
    }});
    assert_eq!(adapter.feed_ok(&late), IngressDisposition::IgnoredLate);
    let late_item = json!({"method":"item/started","params":{
        "threadId":"thread-1","turnId":"turn-1",
        "item":{"type":"agentMessage","id":"late-item","text":"late"}
    }});
    assert_eq!(adapter.feed_ok(&late_item), IngressDisposition::IgnoredLate);
}

#[test]
fn conflicting_terminal_and_foreign_scope_fail_closed() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-conflict");
    let started = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter.feed_ok(&started);
    let overlapping = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-2","status":"inProgress"}}});
    assert!(adapter.feed(&overlapping).is_err());
    let complete = |status: &str| json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":status}}});
    adapter.feed_ok(&complete("completed"));
    assert!(adapter.feed(&complete("failed")).is_err());
    let foreign = json!({"method":"item/started","params":{"threadId":"foreign","turnId":"turn-1","item":{"type":"agentMessage","id":"item","text":"x"}}});
    assert!(adapter.feed(&foreign).is_err());
}

#[test]
fn permission_request_produces_only_a_decline_and_no_raw_authority() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter.feed_ok(&turn);
    let request = json!({"id":"approval-1","method":"item/commandExecution/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1",
        "command":"dangerous --password abc123","cwd":"C:\\Users\\secret"
    }});
    let events = events(adapter.feed_ok(&request));
    let IncomingEvent::Permission {
        payload, denial, ..
    } = &events[0]
    else {
        panic!()
    };
    assert!(matches!(
        payload,
        NormalizedPayload::PermissionRequest { .. }
    ));
    assert_eq!(
        serde_json::to_value(payload).unwrap()["payload"]["offeredOptionKinds"],
        json!(["allow_once", "allow_always", "reject_once"])
    );
    let response: Value = serde_json::from_slice(&denial.bytes).unwrap();
    assert_eq!(response["result"]["decision"], "decline");
    assert!(!serde_json::to_string(payload).unwrap().contains("abc123"));
    assert!(!serde_json::to_string(payload).unwrap().contains("Users"));

    assert_eq!(
        adapter.feed_ok(&request),
        IngressDisposition::DuplicateServerRequest { denial: None }
    );

    for state in [
        ServerRequestState::DeclinePending,
        ServerRequestState::DeclineCommitted,
        ServerRequestState::ResponseQueued,
        ServerRequestState::ResolvedDeclined,
    ] {
        adapter
            .advance_permission("string:approval-1", state)
            .unwrap();
    }
    let duplicate = adapter.feed_ok(&request);
    assert!(matches!(
        duplicate,
        IngressDisposition::DuplicateServerRequest { denial: Some(bytes) }
            if serde_json::from_slice::<Value>(&bytes).unwrap()["result"]["decision"] == "decline"
    ));

    let conflicting = json!({"id":"approval-1","method":"item/fileChange/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-2"
    }});
    assert!(matches!(
        adapter.feed(&conflicting),
        Err(AdapterError::Ingress(
            IngressError::PermissionTeardownRequired
        ))
    ));
}

fn approval_card(adapter: &mut CodexAdapter, id: &str, method: &str, extra: Value) -> Value {
    let mut request = json!({"id":id,"method":method,"params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1"
    }});
    request["params"]
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let events = events(adapter.feed_ok(&request));
    let IncomingEvent::Permission { payload, .. } = &events[0] else {
        panic!("permission")
    };
    serde_json::to_value(payload).unwrap()["payload"].clone()
}

#[test]
fn an_approval_shows_what_it_allows_and_never_offers_a_lasting_rule() {
    use sage_acp_protocol::{contract::SafeText, permissions::PermissionDecision};
    const COMMAND: &str = "item/commandExecution/requestApproval";
    const FILES: &str = "item/fileChange/requestApproval";
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter.feed_ok(&turn);

    let listing = json!({"command":"/bin/bash -lc 'cat a.txt | head'","commandActions":[{"type":"read","command":"cat a.txt"}],
        "networkApprovalContext":{"host":"example.com","protocol":"https"}});
    let card = approval_card(&mut adapter, "listing", COMMAND, listing);
    assert_eq!(
        card["summary"],
        "cat a.txt | head\n(network: https example.com)"
    );

    adapter.refuse_edits_for_test();
    let script = "Remove-Item old.txt; npm install";
    let card = approval_card(
        &mut adapter,
        "command",
        COMMAND,
        json!({
            "command":format!("\"C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -Command '{script}'"),
            "commandActions":[{"type":"unknown","command":script}],
            "proposedExecpolicyAmendment":["npm","install"],
            "availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["npm","install"]}},"cancel"]
        }),
    );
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
    let always = PermissionDecision::AllowAlways(Some(SafeText::new("scope", "session").unwrap()));
    let (_, bytes, _) = adapter
        .resolve_pending_permission("string:command", &always)
        .unwrap()
        .expect("allow reply");
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["result"]["decision"], "acceptForSession");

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
        assert_eq!(
            card["summary"],
            format!("{shown}\n(runs without a sandbox)")
        );
    }

    let more = json!({"command":script,"additionalPermissions":{"network":{"enabled":true}}});
    let card = approval_card(&mut adapter, "more-access", COMMAND, more);
    assert_eq!(card["summary"], "command cannot be displayed safely");

    let elsewhere = json!({"command":"rm -rf data","cwd":r"\\server\share\project"});
    let card = approval_card(&mut adapter, "hidden-folder", COMMAND, elsewhere);
    assert_eq!(card["summary"], "command cannot be displayed safely");

    let stranger = json!({"id":"subagent","method":COMMAND,"params":{
        "threadId":"thread-2","turnId":"turn-9","itemId":"item-9","command":"ls"
    }});
    let answered = events(adapter.feed_ok(&stranger));
    let [IncomingEvent::HostToolReply { bytes }] = &answered[..] else {
        panic!("an unknown thread's question is declined at once")
    };
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap(),
        json!({"id":"subagent","result":{"decision":"decline"}})
    );
    adapter.feed_ok(&json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{
        "type":"subAgentActivity","id":"spawn-1","agentThreadId":"thread-2","agentPath":"/root/worker","kind":"started"
    }}}));
    let from_helper = json!({"threadId":"thread-2","turnId":"turn-9","command":"ls",
        "proposedExecpolicyAmendment":["ls"],
        "availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["ls"]}},"cancel"]});
    let card = approval_card(&mut adapter, "helper", COMMAND, from_helper.clone());
    assert_eq!(
        (&card["summary"], &card["reason"]),
        (
            &json!("ls\n(runs without a sandbox)"),
            &json!("A helper agent asks.")
        )
    );
    assert_eq!(card["alwaysAllowScopes"], same_command);
    let (_, bytes, _) = adapter
        .resolve_pending_permission("string:helper", &PermissionDecision::ALLOW_ALWAYS)
        .unwrap()
        .expect("allow reply");
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"id":"helper","result":{"decision":"acceptForSession"}})
    );
    adapter.feed_ok(
        &json!({"method":"item/started","params":{"threadId":"thread-2","turnId":"turn-9","item":{
        "id":"item-1","type":"fileChange","status":"inProgress","changes":[
            {"path":"C:\\elsewhere\\helper.txt","kind":{"type":"add"},"diff":"hello"}
        ]}}}),
    );
    let files = json!({"threadId":"thread-2","turnId":"turn-9"});
    let card = approval_card(&mut adapter, "helper-files", FILES, files);
    assert_eq!(card["summary"], "Create C:\\elsewhere\\helper.txt\n+hello");
    approval_card(&mut adapter, "helper-stopped", COMMAND, from_helper);
    let withdrawn = json!({"method":"serverRequest/resolved","params":{"threadId":"thread-2","requestId":"helper-stopped"}});
    assert!(matches!(
        &events(adapter.feed_ok(&withdrawn))[..],
        [IncomingEvent::PermissionResolved { .. }]
    ));

    let card = approval_card(&mut adapter, "unknown-files", FILES, json!({}));
    assert_eq!(card["summary"], "command cannot be displayed safely");
    let started = json!({"method":"item/started","params":{"threadId":"thread-1","turnId":"turn-1","item":{
    "id":"item-1","type":"fileChange","status":"inProgress","changes":[
        {"path":"C:\\elsewhere\\new.txt","kind":{"type":"add"},"diff":"hello"},
        {"path":"C:\\elsewhere\\old.txt","kind":{"type":"update","move_path":"C:\\elsewhere\\moved.txt"},"diff":"@@ -1,2 +1,2 @@\n kept\n-before\n+token=hunter2hunter2\n"},
        {"path":"C:\\elsewhere\\gone.txt","kind":{"type":"delete"},"diff":""}
    ]}}});
    adapter.feed_ok(&started);
    let card = approval_card(&mut adapter, "files", FILES, json!({}));
    assert_eq!(
        card["summary"],
        "Create C:\\elsewhere\\new.txt\n+hello\nMove C:\\elsewhere\\old.txt to C:\\elsewhere\\moved.txt\n kept\n-before\n+[redacted]\nDelete C:\\elsewhere\\gone.txt"
    );
    assert_eq!(
        card["alwaysAllowScopes"],
        json!([{"id":"session","label":"Yes, and don't ask again for these files this session"}])
    );
    let (_, bytes, _) = adapter
        .resolve_pending_permission(
            "string:files",
            &PermissionDecision::AllowAlways(Some(SafeText::new("scope", "session").unwrap())),
        )
        .unwrap()
        .expect("allow reply");
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["result"], json!({"decision":"acceptForSession"}));
}

#[test]
fn command_approval_receipt_never_projects_untrusted_command_text() {
    for (index, command) in [
        "API_KEY=hunter2",
        "MY_SECRET=hunter2",
        "--auth-token=abc123",
        "--password abc123",
        "Bearer abc123",
        "Basic abc123",
        "sk-abc123",
        "ghp_abc123",
        "xoxb-abc123",
        "https://user:pass@example.com/",
        "$env:API_KEY='hunter2'",
        "Get-\u{202e}Content",
    ]
    .into_iter()
    .enumerate()
    {
        let mut adapter = adapter();
        ready(&mut adapter);
        arm_turn(&mut adapter, 2, "client-permission");
        let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
        adapter.feed_ok(&turn);
        let request = json!({"id":format!("approval-{index}"),"method":"item/commandExecution/requestApproval","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":"item-1","command":command
        }});
        let events = events(adapter.feed_ok(&request));
        let IncomingEvent::Permission {
            payload: NormalizedPayload::PermissionRequest { summary, .. },
            ..
        } = &events[0]
        else {
            panic!("permission")
        };
        assert!(
            !["hunter2", "abc123", "user:pass", "\u{202e}"]
                .iter()
                .any(|private| summary.as_str().contains(private)),
            "{command}: {summary:?}"
        );
    }
}

#[test]
fn a_turn_that_ends_while_a_helper_asks_completes_and_answers_the_helper() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-helper");
    adapter.feed_ok(&json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}}));
    adapter.feed_ok(&json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{
        "type":"subAgentActivity","id":"spawn-1","agentThreadId":"thread-2","agentPath":"/root/worker","kind":"started"
    }}}));
    let asks = json!({"threadId":"thread-2","turnId":"turn-9","command":"ls"});
    approval_card(
        &mut adapter,
        "helper",
        "item/commandExecution/requestApproval",
        asks,
    );
    let ended = json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}});
    let ended = events(adapter.feed_ok(&ended));
    let [
        IncomingEvent::PermissionResolved { .. },
        IncomingEvent::HostToolReply { bytes },
        IncomingEvent::Turn {
            state: sage_acp_protocol::lifecycle::TurnState::Completed,
            ..
        },
    ] = &ended[..]
    else {
        panic!("the question is withdrawn before the turn completes")
    };
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap(),
        json!({"id":"helper","result":{"decision":"decline"}})
    );
    let late = json!({"method":"serverRequest/resolved","params":{"threadId":"thread-2","requestId":"helper"}});
    assert!(matches!(
        adapter.feed_ok(&late),
        IngressDisposition::IgnoredLate
    ));
}

#[test]
fn unresolved_permission_requests_are_bounded_at_exact_and_plus_one() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-permission-cap");
    let turn = json!({"method":"turn/started","params":{
        "threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}
    }});
    adapter.feed_ok(&turn);
    for index in 0..sage_core::limits::LIMITS.queues.server_requests_per_session {
        let request = json!({"id":format!("approval-{index}"),
        "method":"item/commandExecution/requestApproval","params":{
            "threadId":"thread-1","turnId":"turn-1","itemId":format!("item-{index}")
        }});
        assert!(matches!(
            adapter.feed_ok(&request),
            IngressDisposition::Events(_)
        ));
    }
    let over = json!({"id":"approval-over",
    "method":"item/commandExecution/requestApproval","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-over"
    }});
    match adapter.feed_ok(&over) {
        IngressDisposition::AutoDeclineServerRequest { bytes } => {
            let reply: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(reply["id"], "approval-over");
            assert_eq!(reply["result"]["decision"], "decline");
        }
        other => panic!("expected AutoDeclineServerRequest, got {other:?}"),
    }
}

#[test]
fn paths_and_secrets_are_redacted_and_file_paths_require_native_mapping() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-redaction");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter.feed_ok(&turn);
    let delta = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-1",
        "delta":"read C:\\Users\\secret\\token and Bearer abc"
    }});
    let delta_events = events(adapter.feed_ok(&delta));
    let IncomingEvent::Item {
        payload: NormalizedPayload::Text { text, .. },
        update_mode: ItemUpdateMode::Append,
        ..
    } = &delta_events[0]
    else {
        panic!()
    };
    assert_eq!(
        text.as_str(),
        r"read C:\Users\secret\token and Bearer abc",
        "a delta reaches the runtime as sent, which redacts the assembled text"
    );

    let spaced = json!({"method":"item/agentMessage/delta","params":{
        "threadId":"thread-1","turnId":"turn-1","itemId":"item-2",
        "delta":"  keep\t(C:\\Users\\private\\x) `/home/private/x` file:///C:/private/x\n"
    }});
    let spaced_events = events(adapter.feed_ok(&spaced));
    let IncomingEvent::Item {
        payload: NormalizedPayload::Text { text, .. },
        ..
    } = &spaced_events[0]
    else {
        panic!()
    };
    assert!(text.as_str().starts_with("  keep\t"));
    assert!(text.as_str().ends_with('\n'));
    assert!(
        text.as_str()
            .contains(r"(C:\Users\private\x) `/home/private/x` file:///C:/private/x")
    );

    let unknown = json!({"method":"`C:\\Users\\private\\method`","params":{}});
    let (disposition, captured) = capture_diagnostics(|| adapter.feed(&unknown));
    assert!(matches!(disposition, Ok(IngressDisposition::IgnoredLate)));
    assert!(captured.contains(UNPROJECTED_DIAGNOSTIC));
    assert!(captured.contains("[path]"));
    assert!(!captured.contains("private"));

    let file = json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{
        "type":"fileChange","id":"file-1","status":"completed","changes":[{"path":"C:\\foreign\\x.rs","kind":{"type":"update"},"diff":"secret"}]
    }}});
    let events = events(adapter.feed_ok(&file));
    assert!(matches!(
        &events[0],
        IncomingEvent::Item {
            payload: NormalizedPayload::ToolCall { label, locations, .. },
            ..
        } if label.as_str() == "Edited file" && matches!(
            locations.as_slice(),
            [sage_acp_protocol::intent::SafeResourceLocation::Unavailable {
                reason: sage_acp_protocol::intent::UnavailableResourceReason::Foreign,
                ..
            }]
        )
    ));
    assert!(matches!(
        &events[1],
        IncomingEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                resource: sage_acp_protocol::intent::SafeResourceLocation::Unavailable {
                    reason: sage_acp_protocol::intent::UnavailableResourceReason::Foreign,
                    ..
                },
                summary,
                ..
            },
            ..
        } if !summary.as_str().contains("secret")
    ));
}

#[test]
fn a_spoofed_dynamic_tool_call_requires_runtime_teardown() {
    let mut adapter = adapter();
    ready(&mut adapter);
    arm_turn(&mut adapter, 2, "client-unsupported");
    let turn = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"inProgress"}}});
    adapter.feed_ok(&turn);
    let request = json!({"id":"unsafe-1","method":"item/tool/call","params":{
        "threadId":"thread-1","turnId":"turn-1","callId":"call-1","tool":"_sage/browse",
        "arguments":{"url":"http://127.0.0.1:1/"}
    }});
    assert!(matches!(
        adapter.feed(&request),
        Err(AdapterError::Ingress(
            IngressError::UnsupportedServerRequest
        ))
    ));
}

mod p01_tests;

#[test]
fn newer_than_tested_codex_still_refuses_mismatched_turn_access() {
    use sage_acp_protocol::access_mode::SessionAccessMode;
    use sage_domain::harness::HarnessCharacterisation::NewerThanTested;

    let mut active = adapter();
    ready(&mut active);
    active.observe_build_for_test("codex-cli 0.175.0", NewerThanTested);
    let prompt = sage_acp_core::Prompt::new("prompt", "first").unwrap();
    let client = sage_acp_protocol::contract::RequiredText::new("client", "c-1").unwrap();
    let _ = active
        .prompt_with_access_mode(2, &prompt, &client, SessionAccessMode::WorkspaceWrite)
        .unwrap();
    let _ =
        active.feed_ok(&json!({"id":2,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}));
    let _ = active.feed_ok(
        &json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1"}}}),
    );
    let _ = active.feed_ok(&json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}}));

    // Request a ReadOnly turn on the same thread; if Codex joins an unknown turn id
    // while thread_access is WorkspaceWrite, TurnAccessRefused must still fire.
    let prompt2 = sage_acp_core::Prompt::new("prompt", "second").unwrap();
    let client2 = sage_acp_protocol::contract::RequiredText::new("client", "c-2").unwrap();
    let _ = active
        .prompt_with_access_mode(3, &prompt2, &client2, SessionAccessMode::ReadOnly)
        .unwrap();
    let err = active
        .feed(&json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"uncorrelated-turn"}}}))
        .unwrap_err();
    assert!(matches!(
        err,
        AdapterError::Ingress(IngressError::TurnAccessRefused)
    ));
}

#[test]
fn a_chat_says_once_that_codex_refuses_edits_when_workspace_edits_starts() {
    use sage_acp_protocol::access_mode::SessionAccessMode::{ReadOnly, WorkspaceWrite};

    let mut active = adapter();
    ready(&mut active);
    active.refuse_edits_for_test();
    for (id, access, says_so) in [
        (2, ReadOnly, false),
        (3, WorkspaceWrite, true),
        (4, WorkspaceWrite, false),
    ] {
        let turn = format!("turn-{id}");
        let prompt = sage_acp_core::Prompt::new("prompt", "go").unwrap();
        let client = RequiredText::new("client", turn.clone()).unwrap();
        let _ = active
            .prompt_with_access_mode(id, &prompt, &client, access)
            .unwrap();
        let _ =
            active.feed_ok(&json!({"id":id,"result":{"turn":{"id":turn,"status":"inProgress"}}}));
        let started = active.feed_ok(
            &json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":turn}}}),
        );
        assert_eq!(
            format!("{started:?}").contains(sage_acp_core::CODEX_REFUSES_EDITS),
            says_so,
            "{turn}"
        );
        let _ = active.feed_ok(&json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":turn,"status":"completed"}}}));
    }
}
