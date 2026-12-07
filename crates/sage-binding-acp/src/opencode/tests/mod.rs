use std::path::Path;
use std::sync::Arc;

use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
        EgressResolution, HarnessAdapter,
    },
    prompt::{Prompt, Resource, Resources},
    runtime::NativeRuntime,
    test_support::{prompt_command, prompt_command_with},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{self, Ask, ReadOnly, WorkspaceWrite},
    contract::{RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::{CapabilitySnapshotV1, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
    permissions::PermissionDecision,
};
use sage_test_support::temp_dir::TestTempDir;
use serde_json::{Value, json};

use crate::test_support::*;

mod created_file_tests;

const VERSION: &str = OPENCODE_OBSERVED_VERSION;
const SESSION_ID: &str = "synthetic-session";

fn opencode_root(label: &str) -> TestTempDir {
    let root = TestTempDir::unique_in(
        &sage_test_support::test_paths::temp_dir(),
        &format!("sage-opencode-{label}"),
    );
    std::fs::create_dir_all(&*root).expect("create root");
    root
}

fn ready_opencode(label: &str, epoch: u64) -> (TestTempDir, NativeRuntime) {
    let root = opencode_root(label);
    let runtime = ready_runtime(&root, epoch, label, VERSION);
    (root, runtime)
}

fn deferred_read_only(
    label: &str,
    epoch: u64,
    text: &str,
    client: &str,
) -> (TestTempDir, NativeRuntime) {
    let root = opencode_root(label);
    let mut runtime = switching_runtime(&root, epoch, label, VERSION);
    send(&mut runtime, prompt_command(text, client, ReadOnly));
    (root, runtime)
}

fn scoped_permission_id(label: &str, epoch: u64) -> SageServerRequestId {
    let session = SageAgentSessionId::parse(format!("session-{label}")).expect("session");
    let scoped = crate::runtime::scoped_permission_id(
        &session,
        RuntimeEpoch::new(epoch).expect("epoch"),
        "number:0",
    )
    .expect("scoped request");
    SageServerRequestId::parse(scoped.as_str()).expect("durable request")
}

fn send(runtime: &mut NativeRuntime, command: AdapterCommand) -> Value {
    let egress = runtime.command(command).expect("command");
    written(runtime, egress)
}

fn ingest(runtime: &mut NativeRuntime, value: Value) -> AdapterBatch {
    runtime.ingest(&frame(value), &Mapper).expect("ingest")
}

fn decide(
    runtime: &mut NativeRuntime,
    label: &str,
    epoch: u64,
    decision: PermissionDecision,
) -> AdapterEgress {
    runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: scoped_permission_id(label, epoch),
            decision,
        })
        .expect("permission decision")
}

fn approve(runtime: &mut NativeRuntime, label: &str, epoch: u64) {
    let approval = decide(runtime, label, epoch, PermissionDecision::AllowOnce);
    written(runtime, approval);
}

fn write_first(runtime: &mut NativeRuntime, batch: &AdapterBatch) {
    runtime
        .resolve_egress(batch.egress()[0].token().clone(), EgressResolution::Written)
        .expect("first egress written");
}

fn queue_then_write(runtime: &mut NativeRuntime, batch: &AdapterBatch) {
    let token = batch.egress()[0].token().clone();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("egress queued");
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .expect("egress written");
}

fn response(id: u64, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error_frame(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn update(update: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION_ID,"update":update}})
}

fn tool_call(id: &str, title: &str, kind: &str, status: &str) -> Value {
    update(json!({
        "sessionUpdate":"tool_call","toolCallId":id,"title":title,"kind":kind,
        "status":status,"locations":[],"rawInput":{}
    }))
}

fn tool(id: &str, title: &str, kind: &str, locations: Value, raw_input: Value) -> Value {
    json!({"toolCallId":id,"title":title,"kind":kind,"status":"pending",
        "locations":locations,"rawInput":raw_input})
}

fn path_tool(id: &str, path: &Path) -> Value {
    let path = path.to_str().expect("path");
    tool(
        id,
        path,
        "edit",
        json!([{"path":path}]),
        json!({"filepath":path}),
    )
}

fn permission_frame(id: Value, session: &str, tool_call: Value, options: &[&str]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|option| match *option {
            "once" => json!({"optionId":"once","kind":"allow_once","name":"Allow once"}),
            "always" => json!({"optionId":"always","kind":"allow_always","name":"Always allow"}),
            _ => json!({"optionId":"reject","kind":"reject_once","name":"Reject"}),
        })
        .collect();
    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
        "sessionId":session,"toolCall":tool_call,"options":options
    }})
}

fn client_write(id: u64, session: &str, path: &Path, content: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"fs/write_text_file","params":{
        "sessionId":session,"path":path.to_str().expect("path"),"content":content
    }})
}

fn captured_fixture(target: &Path) -> Value {
    let escaped = serde_json::to_string(target.to_str().expect("target path")).expect("escaped");
    serde_json::from_str(
        &include_str!("../../testdata/opencode_real_allow_write_20260929.json")
            .replace("__TARGET__", &escaped[1..escaped.len() - 1]),
    )
    .expect("captured fixture")
}

fn permission_case(
    root: &Path,
    label: &str,
    kind: &str,
    target: Option<&Path>,
    mode: SessionAccessMode,
) -> AdapterBatch {
    let mut runtime = ready_runtime(root, 37, label, VERSION);
    send(&mut runtime, prompt_command("run a tool", label, mode));
    ingest(
        &mut runtime,
        tool_call("workspace-tool", "tool", kind, "pending"),
    );
    let (locations, raw_input) = target.map_or((json!([]), json!({"command":"pwd"})), |path| {
        let path = path.to_str().expect("path");
        (json!([{"path":path}]), json!({"filepath":path}))
    });
    let tool = tool("workspace-tool", "tool", kind, locations, raw_input);
    ingest(
        &mut runtime,
        permission_frame(json!(0), SESSION_ID, tool, &["once", "reject"]),
    )
}

fn ask_edit(label: &str) -> (TestTempDir, NativeRuntime) {
    let (root, mut runtime) = ready_opencode(label, 38);
    send(&mut runtime, prompt_command("edit a file", label, Ask));
    ingest(
        &mut runtime,
        tool_call("ask-tool", "write", "edit", "pending"),
    );
    let tool = path_tool("ask-tool", &root.join("ask-target.txt"));
    let options = ["once", "always", "reject"];
    let permission = ingest(
        &mut runtime,
        permission_frame(json!(0), SESSION_ID, tool, &options),
    );
    assert_card(&permission, "must not auto-allow", "must show a card");
    (root, runtime)
}

fn reject_only_edit_permission(
    mode: SessionAccessMode,
    label: &str,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    let (root, mut runtime) = ready_opencode(label, 41);
    send(&mut runtime, prompt_command("edit", label, mode));
    ingest(
        &mut runtime,
        tool_call("reject-only-tool", "write", "edit", "pending"),
    );
    let tool = path_tool("reject-only-tool", &root.join("new-file.txt"));
    let permission = permission_frame(json!(0), SESSION_ID, tool, &["reject"]);
    runtime.ingest(&frame(permission), &Mapper)
}

fn session_core(runtime: &NativeRuntime) -> CapabilitySnapshotV1 {
    let capabilities = runtime.capabilities().expect("capabilities");
    assert!(capabilities.new_session && capabilities.prompt);
    assert!(capabilities.cancel && capabilities.close_session);
    assert!(!capabilities.resume_session && !capabilities.load_session);
    capabilities
}

fn first_egress(batch: &AdapterBatch) -> Value {
    egress_value(&batch.egress()[0])
}

fn outcome(egress: &AdapterEgress) -> Value {
    egress_value(egress)["result"]["outcome"].clone()
}

fn has_card(batch: &AdapterBatch) -> bool {
    batch
        .events()
        .iter()
        .any(|event| matches!(event, AdapterEvent::PermissionRequest { .. }))
}

fn assert_card(batch: &AdapterBatch, unanswered: &str, shown: &str) {
    assert!(batch.egress().is_empty(), "{unanswered}");
    assert!(has_card(batch), "{shown}");
}

fn assert_asks(batch: &AdapterBatch) {
    assert_card(batch, "must not auto-allow", "must show a card");
}

fn request_id(batch: &AdapterBatch) -> String {
    batch
        .events()
        .iter()
        .find_map(|event| match event {
            AdapterEvent::PermissionRequest {
                external_request_id,
                ..
            } => Some(external_request_id.as_str().to_owned()),
            _ => None,
        })
        .expect("permission card")
}

fn has_turn(events: &[AdapterEvent], expected: TurnState) -> bool {
    events
        .iter()
        .any(|event| matches!(event, AdapterEvent::Turn { state, .. } if *state == expected))
}

fn has_tool_state(events: &[AdapterEvent], expected: ToolState) -> bool {
    events.iter().any(|event| {
        matches!(event, AdapterEvent::Item { tool_state: Some(state), .. } if *state == expected)
    })
}

fn has_error(events: &[AdapterEvent], expected: Option<&str>) -> bool {
    events.iter().any(|event| {
        matches!(event, AdapterEvent::Error(NormalizedPayload::Error { code, .. })
            if expected.is_none_or(|expected| code.as_str() == expected))
    })
}

fn acknowledged(batch: &AdapterBatch) -> bool {
    matches!(batch.events(), [AdapterEvent::Acknowledged])
}

#[test]
fn advertised_prompt_files_reach_the_opencode_wire_as_resources() {
    let root = opencode_root("files");
    let mut runtime = configured_runtime(&root, 1, "files", VERSION, true, "build", true);
    assert!(runtime.capabilities().unwrap().prompt_resources);
    let mut prompt = Prompt::new("prompt", "Inspect this file").unwrap();
    prompt.resources = Resources(Arc::new(vec![Resource {
        id: "file-1".into(),
        name: "one.txt".into(),
        bytes: b"resource content".to_vec(),
    }]));
    let egress = runtime
        .command(prompt_command_with(prompt, "file-message", ReadOnly))
        .unwrap();
    let value = egress_value(&egress);
    assert_eq!(value["method"], "session/prompt");
    assert_eq!(
        value["params"]["prompt"][1]["resource"]["text"],
        "resource content"
    );
}

#[test]
fn factory_runtime_accepts_the_observed_initialize_command() {
    let root = opencode_root("runtime");
    let mut runtime = constructed_runtime(&root, 1, "opencode-runtime", VERSION);
    assert!(runtime.command(AdapterCommand::Initialize).is_ok());
}

#[cfg(windows)]
#[test]
fn opencode_launch_spec_carries_the_windows_process_baseline_environment() {
    let root = opencode_root("env");
    let mut runtime = constructed_runtime(&root, 11, "opencode-env", VERSION);
    let spec = runtime.launch_spec().expect("launch spec");
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    assert!(
        spec.environment
            .as_slice()
            .iter()
            .any(|(key, value)| key == "SystemRoot" && value == &system_root),
        "an OpenCode launch spec without SystemRoot makes the native child fail fast"
    );
}

#[cfg(windows)]
#[test]
fn opencode_launch_spec_forces_a_client_permission_round_trip() {
    let root = opencode_root("policy");
    let value = policy_config(&mut constructed_runtime(
        &root,
        12,
        "opencode-policy",
        VERSION,
    ));
    assert!(value.get("agent").is_none());
    assert_eq!(value["permission"]["*"], "ask");
    assert_eq!(value["permission"]["read"], "allow");
}

#[test]
fn factory_runtime_replays_the_synthetic_open_code_smoke_turn() {
    let root = opencode_root("smoke");
    let mut runtime = constructed_runtime(&root, 2, "opencode-smoke", VERSION);
    assert_eq!(policy_config(&mut runtime)["permission"]["*"], "ask");
    let mut inbound = inbound_smoke_frames().into_iter();
    initialize_runtime(&mut runtime);
    let initialized = ingest(&mut runtime, inbound.next().expect("initialize response"));
    assert!(matches!(
        initialized.events(),
        [AdapterEvent::Initialized { .. }]
    ));
    assert!(initialized.egress().is_empty());
    let invalid_response = runtime
        .ingest(
            &frame(error_frame(Value::Null, -32601, "Method not found")),
            &Mapper,
        )
        .err()
        .expect("null-id method rejection must fail closed");
    assert_eq!(invalid_response, AdapterRuntimeError::Frame);
    session_core(&runtime);
    open_session_command(&mut runtime, r"C:\fixture-workspace\opencode\smoke");
    let session = inbound.next().expect("session response");
    let ready = ingest(
        &mut runtime,
        mode_session_response(session, "build", &["build"]),
    );
    assert!(matches!(
        ready.events(),
        [AdapterEvent::SessionReady { loaded: false, .. }]
    ));
    send(
        &mut runtime,
        prompt_command("synthetic prompt", "synthetic-client", WorkspaceWrite),
    );
    let events: Vec<AdapterEvent> = inbound
        .flat_map(|value| ingest(&mut runtime, value).events().to_vec())
        .collect();

    assert!(has_turn(&events, TurnState::Running));
    assert_eq!(
        events
            .iter()
            .filter_map(|event| match event {
                AdapterEvent::Item {
                    lifecycle,
                    payload: NormalizedPayload::ThoughtSummary { .. },
                    ..
                } => Some(*lifecycle),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [
            ItemLifecycle::Streaming,
            ItemLifecycle::Streaming,
            ItemLifecycle::Streaming,
            ItemLifecycle::Completed
        ]
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AdapterEvent::Item {
            payload: NormalizedPayload::Text { text },
            ..
        } if text.as_str() == "synthetic final"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AdapterEvent::Usage {
            payload: NormalizedPayload::Usage {
                input_tokens: 6,
                output_tokens: 0,
                context_window: Some(4096),
            },
            ..
        }
    )));
    assert!(has_turn(&events, TurnState::Completed));
}

#[test]
fn an_uncharacterised_admitted_build_still_attempts_the_mandatory_session_core() {
    let root = opencode_root("uncharacterised");
    let mut runtime = constructed_runtime(&root, 3, "opencode-uncharacterised", "1.18.22");
    initialize_runtime(&mut runtime);
    let initialize = inbound_smoke_frames().into_iter().next();
    ingest(&mut runtime, initialize.expect("initialize response"));

    let capabilities = session_core(&runtime);
    assert!(!capabilities.rewind.fork_at && !capabilities.active_turn_steer);
    assert_eq!(capabilities.model_count, 0);
    assert_eq!(capabilities.config_count, 0);
    assert!(
        runtime
            .command(AdapterCommand::NewSession {
                native_root: r"C:\fixture-workspace\opencode\unknown".into(),
                model: None,
            })
            .is_ok()
    );
}

#[test]
fn new_session_auth_refusal_is_not_reported_as_a_protocol_error() {
    let root = opencode_root("sign-in");
    let mut runtime = constructed_runtime(&root, 4, "opencode-sign-in", VERSION);
    initialize_runtime(&mut runtime);
    let mut initialized = inbound_smoke_frames()
        .into_iter()
        .next()
        .expect("initialize response");
    initialized["result"]["authMethods"] = json!([{"id": "opencode-login", "name": "Login"}]);
    ingest(&mut runtime, initialized);
    open_session_command(&mut runtime, r"C:\fixture-workspace\opencode\auth");

    assert!(matches!(
        runtime.ingest(
            &frame(error_frame(json!(2), -32000, "authentication required")),
            &Mapper,
        ),
        Err(AdapterRuntimeError::SignInRequired)
    ));
    assert!(
        runtime.refusal_detail().is_none(),
        "OpenCode's refusal carries no generic sign-in notice"
    );
}

#[test]
fn an_admitted_opencode_turn_cancels_through_the_standard_acp_notification() {
    let (_root, mut runtime) = ready_opencode("opencode-cancel", 5);
    send(
        &mut runtime,
        prompt_command("synthetic prompt", "cancel-client", WorkspaceWrite),
    );

    let cancel = runtime
        .command(AdapterCommand::Cancel)
        .expect("cancel command");
    assert!(cancel.token().is_notification());
    let value = written(&mut runtime, cancel);
    assert_eq!(value["method"], "session/cancel");
    assert_eq!(value["params"]["sessionId"], SESSION_ID);
    assert!(value.get("id").is_none());
    let settled = ingest(
        &mut runtime,
        response(3, json!({"stopReason": "cancelled"})),
    );

    assert!(has_turn(settled.events(), TurnState::Cancelled));
}

#[test]
fn read_only_mode_is_acknowledged_before_opencode_receives_the_prompt() {
    let root = opencode_root("read-only-mode");
    let mut runtime = switching_runtime(&root, 13, "opencode-read-only-mode", VERSION);
    let request = send(
        &mut runtime,
        prompt_command("read the project", "read-only-client", ReadOnly),
    );
    assert_eq!(request["method"], "session/set_mode");
    assert_eq!(request["params"]["modeId"], "build");
    let selected = ingest(&mut runtime, response(3, json!({})));
    assert_eq!(selected.egress().len(), 1);
    assert_eq!(first_egress(&selected)["method"], "session/prompt");
    write_first(&mut runtime, &selected);
    ingest(&mut runtime, response(4, json!({"stopReason":"end_turn"})));
    let second = prompt_command("read again", "second-read-client", ReadOnly);
    assert_eq!(send(&mut runtime, second)["method"], "session/prompt");
    ingest(&mut runtime, response(5, json!({"stopReason":"end_turn"})));
    let write_mode = runtime
        .command(prompt_command(
            "edit a file",
            "write-mode-client",
            WorkspaceWrite,
        ))
        .expect("write-mode selection");
    assert_eq!(egress_value(&write_mode)["method"], "session/prompt");
}

#[test]
fn read_only_opencode_declines_the_real_binary_write_permission_request() {
    let (_root, mut runtime) = ready_opencode("opencode-permission", 34);
    let first = prompt_command("Create x2.txt", "readonly-write", ReadOnly);
    assert_eq!(send(&mut runtime, first)["method"], "session/prompt");
    let id = "call_function_m2pmbkrdd3p8_1";
    ingest(&mut runtime, tool_call(id, "write", "edit", "pending"));
    let tool = tool(id, "x2.txt", "edit", json!([]), json!({}));
    let permission = runtime
        .ingest(
            &frame(permission_frame(
                json!(0),
                SESSION_ID,
                tool,
                &["once", "reject"],
            )),
            &Mapper,
        )
        .expect("read-only request must be declined, not tear down");
    assert_eq!(permission.egress().len(), 1);
    assert_eq!(first_egress(&permission)["id"], 0);
    assert_eq!(outcome(&permission.egress()[0])["outcome"], "cancelled");
    runtime
        .commit_mandatory_egress(permission.egress()[0].token())
        .expect("decline committed before write");
    queue_then_write(&mut runtime, &permission);
    let settled = ingest(
        &mut runtime,
        update(json!({
            "sessionUpdate":"tool_call_update","toolCallId":id,"title":"write","kind":"edit",
            "status":"failed",
            "rawOutput":{"error":"The user rejected permission to use this specific tool call."}
        })),
    );
    assert!(has_tool_state(settled.events(), ToolState::Declined));
}

#[test]
fn workspace_write_asks_before_an_edit_outside_the_project() {
    let label = "opencode-workspace-outside";
    let (root, mut runtime) = ready_opencode(label, 36);
    send(
        &mut runtime,
        prompt_command("edit a file", "workspace-outside", WorkspaceWrite),
    );
    ingest(
        &mut runtime,
        tool_call("outside-edit", "write", "edit", "pending"),
    );
    let outside = root.parent().expect("parent").join("outside.txt");
    let tool = path_tool("outside-edit", &outside);
    let permission = ingest(
        &mut runtime,
        permission_frame(json!(0), SESSION_ID, tool, &["once", "reject"]),
    );
    assert_card(
        &permission,
        "outside edit must not auto-allow",
        "must show a card",
    );
    let offered = permission
        .events()
        .iter()
        .find_map(|event| match event {
            AdapterEvent::PermissionRequest { payload, .. } => {
                Some(serde_json::to_value(payload).expect("payload"))
            }
            _ => None,
        })
        .expect("OpenCode permission payload");
    assert_eq!(
        offered["payload"]["offeredOptionKinds"],
        json!(["allow_once", "reject_once"])
    );
    let decision = decide(&mut runtime, label, 36, PermissionDecision::DENY);
    assert_eq!(outcome(&decision)["outcome"], "cancelled");
}

#[test]
fn numeric_permission_ids_are_distinct_across_opencode_sessions() {
    let root = opencode_root("request-scope");
    let request_id = |label| {
        request_id(&permission_case(
            &root,
            label,
            "execute",
            None,
            WorkspaceWrite,
        ))
    };
    assert_ne!(request_id("session-one"), request_id("session-two"));
}

#[test]
fn maximum_length_wire_permission_id_has_bounded_durable_identity() {
    let (_root, mut runtime) = ready_opencode("long-request", 52);
    send(
        &mut runtime,
        prompt_command("run a tool", "long-request", Ask),
    );
    ingest(
        &mut runtime,
        tool_call("long-tool", "run", "execute", "pending"),
    );
    let tool = tool(
        "long-tool",
        "run",
        "execute",
        json!([]),
        json!({"command":"pwd"}),
    );
    let request = permission_frame(json!("x".repeat(512)), SESSION_ID, tool, &["once"]);
    let permission = runtime
        .ingest(&frame(request), &Mapper)
        .expect("bounded permission");
    assert!(request_id(&permission).len() <= 512);
}

#[test]
fn workspace_write_auto_allows_an_inside_edit_once() {
    let root = opencode_root("inside");
    let path = root.join("inside.txt");
    assert!(!path.exists(), "this is a new-file request");
    let permission = permission_case(
        &root,
        "workspace-inside",
        "edit",
        Some(&path),
        WorkspaceWrite,
    );
    assert!(!has_card(&permission));
    assert_eq!(permission.egress().len(), 1);
    let selected = outcome(&permission.egress()[0]);
    assert_eq!(selected["outcome"], "selected");
    assert_eq!(selected["optionId"], "once");
}

#[test]
fn workspace_write_never_approves_an_edit_for_a_foreign_session() {
    let (root, mut runtime) = ready_opencode("workspace-foreign", 40);
    send(
        &mut runtime,
        prompt_command("edit", "workspace-foreign", WorkspaceWrite),
    );
    ingest(
        &mut runtime,
        tool_call("foreign-tool", "write", "edit", "pending"),
    );
    let tool = path_tool("foreign-tool", &root.join("inside.txt"));
    let request = permission_frame(json!(0), "foreign-session", tool, &["once"]);
    let result = runtime.ingest(&frame(request), &Mapper);
    assert!(
        result.is_err(),
        "foreign session must never receive automatic approval"
    );
}

#[test]
fn workspace_write_asks_for_parent_traversal() {
    let root = opencode_root("traversal");
    let path = root.join("..").join("outside.txt");
    let label = "workspace-traversal";
    assert_asks(&permission_case(
        &root,
        label,
        "edit",
        Some(&path),
        WorkspaceWrite,
    ));
}

#[test]
fn workspace_write_asks_for_an_ads_or_device_filename() {
    for filename in ["safe.txt:alternate", "CON.txt"] {
        let root = opencode_root("unsafe-name");
        let path = root.join(filename);
        let label = "workspace-unsafe-name";
        let permission = permission_case(&root, label, "edit", Some(&path), WorkspaceWrite);
        assert_card(
            &permission,
            &format!("{filename} needs a card"),
            "must show a card",
        );
    }
}

#[test]
fn workspace_write_asks_when_an_edit_request_has_no_target_path() {
    let root = opencode_root("no-target");
    let label = "workspace-no-target";
    assert_asks(&permission_case(&root, label, "edit", None, WorkspaceWrite));
}

#[test]
fn workspace_write_asks_when_an_inside_file_is_hard_linked_outside() {
    let root = opencode_root("hardlink-root");
    let outside = opencode_root("hardlink-outside");
    let external = outside.join("linked.txt");
    std::fs::write(&external, b"original").expect("create external file");
    let path = root.join("linked.txt");
    std::fs::hard_link(&external, &path).expect("create hard link");
    let label = "workspace-hardlink";
    assert_asks(&permission_case(
        &root,
        label,
        "edit",
        Some(&path),
        WorkspaceWrite,
    ));
}

#[cfg(windows)]
#[test]
fn workspace_write_asks_when_an_inside_junction_points_outside() {
    let root = opencode_root("junction-root");
    let outside = opencode_root("junction-outside");
    let link = root.join("alias");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&*outside)
        .status()
        .expect("create junction command");
    assert!(status.success(), "create junction");
    let path = link.join("outside.txt");
    let label = "workspace-junction";
    assert_asks(&permission_case(
        &root,
        label,
        "edit",
        Some(&path),
        WorkspaceWrite,
    ));
}

#[test]
fn workspace_write_asks_for_non_edit_tools() {
    for kind in ["execute", "fetch", "task", "other"] {
        let root = opencode_root(kind);
        let label = format!("workspace-{kind}");
        let permission = permission_case(&root, &label, kind, None, WorkspaceWrite);
        assert_card(
            &permission,
            &format!("{kind} must not auto-allow"),
            &format!("{kind} must show a card"),
        );
    }
}

#[test]
fn ask_mode_sends_an_edit_to_the_user_permission_card() {
    let root = opencode_root("ask-edit");
    let path = root.join("ask-edit.txt");
    assert_asks(&permission_case(
        &root,
        "ask-edit",
        "edit",
        Some(&path),
        Ask,
    ));
}

#[test]
fn ask_mode_approval_sends_allow_once_and_accepts_the_tool_completion() {
    let (root, mut runtime) = ask_edit("ask-allow");
    let selected = decide(&mut runtime, "ask-allow", 38, PermissionDecision::AllowOnce);
    let selected_outcome = outcome(&selected);
    assert_eq!(selected_outcome["outcome"], "selected");
    assert_eq!(selected_outcome["optionId"], "once");
    written(&mut runtime, selected);
    let path = root.join("ask-target.txt");
    let completed = ingest(
        &mut runtime,
        update(json!({
            "sessionUpdate":"tool_call_update","toolCallId":"ask-tool",
            "title":"ask-target.txt","status":"completed",
            "content":[{"type":"content","content":{"type":"text","text":"Wrote file successfully."}}],
            "rawOutput":{"output":"Wrote file successfully.","metadata":{
                "diagnostics":{},"filepath":path.to_str().expect("path"),
                "exists":false,"truncated":false
            }}
        })),
    );
    assert!(has_tool_state(completed.events(), ToolState::Completed));
}

#[test]
fn ask_mode_always_allow_selects_the_native_opencode_option() {
    let (_root, mut runtime) = ask_edit("ask-always");
    let decision = PermissionDecision::ALLOW_ALWAYS;
    let selected = decide(&mut runtime, "ask-always", 38, decision);
    assert_eq!(outcome(&selected)["optionId"], "always");
}

#[test]
fn approved_real_opencode_client_write_is_bounded_to_its_permission_target() {
    let (root, mut runtime) = ask_edit("client-write");
    approve(&mut runtime, "client-write", 38);
    let path = root.join("ask-target.txt");
    let result = ingest(
        &mut runtime,
        client_write(2, SESSION_ID, &path, "RAW APPROVED PROBE"),
    );
    assert_eq!(first_egress(&result)["id"], 2);
    assert_eq!(first_egress(&result)["result"], json!({}));
    queue_then_write(&mut runtime, &result);
    assert_eq!(
        std::fs::read_to_string(path).expect("written file"),
        "RAW APPROVED PROBE"
    );
}

#[test]
fn captured_opencode_allow_and_client_write_frame_shape_round_trips() {
    let (root, mut runtime) = ready_opencode("captured-fs", 51);
    send(
        &mut runtime,
        prompt_command("write fixture file", "captured-fs", Ask),
    );
    ingest(
        &mut runtime,
        tool_call("fixture-tool", "write", "edit", "pending"),
    );
    let target = root.join("captured.txt");
    let fixture = captured_fixture(&target);
    let permission = ingest(&mut runtime, fixture["permission"].clone());
    assert!(has_card(&permission));
    approve(&mut runtime, "captured-fs", 51);
    let write = ingest(&mut runtime, fixture["clientWrite"].clone());
    assert_eq!(first_egress(&write)["result"], json!({}));
    assert_eq!(
        std::fs::read_to_string(target).expect("target"),
        "RAW APPROVED PROBE"
    );
}

#[test]
fn client_write_refuses_wrong_session_target_and_duplicate_without_teardown() {
    let (root, mut runtime) = ask_edit("client-write-refusal");
    let target = root.join("ask-target.txt");
    let other = root.join("other.txt");
    for (id, session, path) in [
        (3, "wrong-session", target.as_path()),
        (4, SESSION_ID, other.as_path()),
        (5, SESSION_ID, target.as_path()),
    ] {
        let response = ingest(&mut runtime, client_write(id, session, path, "NO"));
        assert!(first_egress(&response)["error"].is_object());
        assert!(has_error(response.events(), None));
        assert!(!path.exists());
    }
    approve(&mut runtime, "client-write-refusal", 38);
    let oversized = "X".repeat(512 * 1024 + 1);
    let oversized = ingest(
        &mut runtime,
        client_write(10, SESSION_ID, &target, &oversized),
    );
    assert_eq!(first_egress(&oversized)["error"]["code"], -32602);
    assert!(!target.exists());
    for (id, expected_success) in [(6, true), (7, false)] {
        let content = if expected_success { "YES" } else { "REPLAY" };
        let response = ingest(&mut runtime, client_write(id, SESSION_ID, &target, content));
        assert_eq!(
            first_egress(&response)["result"].is_object(),
            expected_success
        );
    }
    assert_eq!(std::fs::read_to_string(target).expect("target"), "YES");
    assert!(!other.exists());
}

#[test]
fn client_fs_read_and_unknown_methods_receive_errors() {
    let (_root, mut runtime) = ask_edit("client-fs-unknown");
    for (id, method, code) in [(8, "fs/read_text_file", -32000), (9, "fs/other", -32601)] {
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}});
        let response = ingest(&mut runtime, request);
        assert_eq!(first_egress(&response)["error"]["code"], code);
    }
}

#[test]
fn client_write_refuses_when_another_tool_is_pending() {
    let (root, mut runtime) = ask_edit("client-write-concurrent");
    ingest(
        &mut runtime,
        tool_call("other-tool", "another edit", "edit", "pending"),
    );
    approve(&mut runtime, "client-write-concurrent", 38);
    let path = root.join("ask-target.txt");
    let response = ingest(
        &mut runtime,
        client_write(12, SESSION_ID, &path, "must not appear"),
    );
    assert_eq!(first_egress(&response)["error"]["code"], -32000);
    assert!(has_error(response.events(), None));
    assert!(!path.exists());
}

#[test]
fn ask_mode_denial_sends_cancelled_and_leaves_the_target_absent() {
    let (root, mut runtime) = ask_edit("ask-deny");
    let denied = decide(&mut runtime, "ask-deny", 38, PermissionDecision::DENY);
    assert_eq!(outcome(&denied)["outcome"], "cancelled");
    let token = denied.into_token();
    runtime
        .commit_mandatory_egress(&token)
        .expect("durable decline");
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .expect("decline written");
    assert!(
        !root.join("ask-target.txt").exists(),
        "denied synthetic tool must not create the file"
    );
}

#[test]
fn ask_mode_sends_bash_to_the_user_permission_card() {
    let root = opencode_root("ask-bash");
    assert_asks(&permission_case(&root, "ask-bash", "execute", None, Ask));
}

#[test]
fn read_only_cancels_reject_only_permission_requests() {
    let permission = reject_only_edit_permission(ReadOnly, "reject-only-readonly")
        .expect("read-only must cancel");
    assert_eq!(permission.egress().len(), 1);
    assert_eq!(outcome(&permission.egress()[0])["outcome"], "cancelled");
}

#[test]
fn ask_mode_shows_a_card_for_reject_only_permission_requests() {
    let permission =
        reject_only_edit_permission(Ask, "reject-only-ask").expect("ask must show a card");
    assert_asks(&permission);
}

#[test]
fn workspace_write_shows_a_card_when_auto_allow_is_not_offered() {
    let permission = reject_only_edit_permission(WorkspaceWrite, "reject-only-workspace")
        .expect("workspace write must show a card");
    assert_asks(&permission);
}

#[test]
fn ask_mode_flags_an_edit_that_completed_without_user_approval() {
    let (_root, mut runtime) = ready_opencode("ask-unsafe", 39);
    send(&mut runtime, prompt_command("read only", "ask-unsafe", Ask));
    let violated = ingest(
        &mut runtime,
        tool_call("unapproved-edit", "write", "edit", "completed"),
    );
    assert!(has_error(violated.events(), Some("askSafetyViolation")));
}

#[test]
fn read_only_unpermitted_edit_completion_raises_a_visible_safety_alert() {
    let (_root, mut runtime) = ready_opencode("opencode-unsafe", 35);
    send(
        &mut runtime,
        prompt_command("read only", "unsafe-client", ReadOnly),
    );
    let violated = ingest(
        &mut runtime,
        tool_call("unexpected-edit", "write", "edit", "completed"),
    );
    assert!(has_error(
        violated.events(),
        Some("readOnlySafetyViolation")
    ));
    assert!(has_turn(violated.events(), TurnState::Failed));
    assert!(
        violated
            .egress()
            .iter()
            .any(|egress| egress_value(egress)["method"] == "session/cancel")
    );
}

#[test]
fn rejected_read_only_mode_never_emits_an_opencode_prompt() {
    let (_root, mut runtime) = deferred_read_only(
        "opencode-mode-reject",
        14,
        "create x.txt",
        "rejected-mode-client",
    );
    assert!(matches!(
        runtime.ingest(
            &frame(error_frame(json!(3), -32602, "mode unavailable")),
            &Mapper,
        ),
        Err(AdapterRuntimeError::ConfigMutationRejected)
    ));
}

#[test]
fn stop_before_mode_ack_cancels_the_deferred_turn_without_prompting() {
    let (_root, mut runtime) =
        deferred_read_only("opencode-stop-mode", 16, "create x.txt", "stop-mode-client");
    let cancel = send(&mut runtime, AdapterCommand::Cancel);
    assert_eq!(cancel["method"], "session/cancel");
    let ack = runtime
        .ingest(&frame(response(3, json!({}))), &Mapper)
        .expect("mode acknowledged after stop");
    assert!(
        ack.egress().is_empty(),
        "stopped mode selection must not release a prompt"
    );
    assert!(has_turn(ack.events(), TurnState::Cancelled));
}

#[test]
fn stop_after_mode_ack_cancels_the_released_prompt() {
    let (_root, mut runtime) = deferred_read_only(
        "opencode-stop-after-mode",
        18,
        "read the project",
        "stop-after-mode-client",
    );
    let selected = ingest(&mut runtime, response(3, json!({})));
    assert_eq!(first_egress(&selected)["method"], "session/prompt");
    write_first(&mut runtime, &selected);
    send(&mut runtime, AdapterCommand::Cancel);
    let settled = ingest(&mut runtime, response(4, json!({"stopReason":"cancelled"})));
    assert!(has_turn(settled.events(), TurnState::Cancelled));
}

#[test]
fn close_before_mode_ack_never_releases_a_prompt_in_either_response_order() {
    for close_first in [false, true] {
        let (_root, mut runtime) = deferred_read_only(
            "opencode-close-mode",
            17,
            "create x.txt",
            "close-mode-client",
        );
        send(&mut runtime, AdapterCommand::CloseSession);
        let (mode_ack, close_ack) = (response(3, json!({})), response(4, json!({})));
        let (first, second) = if close_first {
            (close_ack, mode_ack)
        } else {
            (mode_ack, close_ack)
        };
        let first_batch = ingest(&mut runtime, first);
        let second_batch = ingest(&mut runtime, second);
        assert!(first_batch.egress().is_empty() && second_batch.egress().is_empty());
        assert!(
            has_turn(first_batch.events(), TurnState::Cancelled)
                || has_turn(second_batch.events(), TurnState::Cancelled)
        );
    }
}

#[test]
fn rejected_close_egress_does_not_release_a_deferred_prompt() {
    let (_root, mut runtime) = deferred_read_only(
        "opencode-close-rejected",
        19,
        "create x.txt",
        "close-rejected-client",
    );
    let close = runtime
        .command(AdapterCommand::CloseSession)
        .expect("close request");
    runtime
        .resolve_egress(close.into_token(), EgressResolution::QueueRejected)
        .expect("close rejected");
    let ack = ingest(&mut runtime, response(3, json!({})));
    assert!(ack.egress().is_empty());
    assert!(has_turn(ack.events(), TurnState::Cancelled));
}

#[test]
fn missing_read_only_mode_cannot_send_an_opencode_prompt() {
    let root = opencode_root("mode-missing");
    let label = "opencode-mode-missing";
    let mut runtime = ready_runtime_with_mode(&root, 15, label, VERSION, false, "plan");
    assert!(matches!(
        runtime.command(prompt_command(
            "create x.txt",
            "missing-mode-client",
            ReadOnly
        )),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
    assert!(matches!(
        runtime.command(prompt_command(
            "read this repo",
            "build-client",
            WorkspaceWrite
        )),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
}

#[test]
fn an_admitted_opencode_session_closes_through_the_native_session_close_request() {
    let (_root, mut runtime) = ready_opencode("opencode-close", 6);

    let value = send(&mut runtime, AdapterCommand::CloseSession);
    assert_eq!(value["method"], "session/close");
    assert_eq!(value["params"]["sessionId"], SESSION_ID);
    assert_eq!(value["id"], 3);
    let acknowledgement = ingest(&mut runtime, response(3, json!({})));

    assert!(acknowledged(&acknowledgement));
}

#[test]
fn an_opencode_close_acknowledged_before_the_prompt_response_still_settles_the_turn() {
    let (_root, mut runtime) = ready_opencode("opencode-close-race", 9);
    send(
        &mut runtime,
        prompt_command("synthetic prompt", "close-race-client", WorkspaceWrite),
    );
    assert_eq!(send(&mut runtime, AdapterCommand::CloseSession)["id"], 4);

    let acknowledgement = ingest(&mut runtime, response(4, json!({})));
    assert!(acknowledged(&acknowledgement));
    let settled = runtime
        .ingest(
            &frame(response(3, json!({"stopReason": "end_turn"}))),
            &Mapper,
        )
        .expect("prompt response after close acknowledgement");

    assert!(has_turn(settled.events(), TurnState::Completed));
    assert!(matches!(
        runtime.command(prompt_command(
            "after close",
            "after-close-client",
            WorkspaceWrite
        )),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn an_opencode_prompt_response_before_the_close_acknowledgement_settles_both() {
    let (_root, mut runtime) = ready_opencode("opencode-close-settled", 10);
    send(
        &mut runtime,
        prompt_command("synthetic prompt", "close-settled-client", WorkspaceWrite),
    );
    send(&mut runtime, AdapterCommand::CloseSession);

    let settled = ingest(&mut runtime, response(3, json!({"stopReason": "end_turn"})));
    let acknowledgement = ingest(&mut runtime, response(4, json!({})));

    assert!(has_turn(settled.events(), TurnState::Completed));
    assert!(acknowledged(&acknowledgement));
}

#[test]
fn opencode_runtime_relative_uses_platform_native_separators() {
    let profile = crate::profile_for("opencode").expect("opencode profile");
    let requirement = profile.package_manifest.expect("opencode manifest");
    let relative = super::runtime_relative(requirement).expect("runtime relative path");
    let expected = std::path::PathBuf::from("node_modules")
        .join(requirement.package_dir)
        .join("bin")
        .join("opencode.exe");
    assert_eq!(relative.as_os_str(), expected.as_os_str());
    #[cfg(windows)]
    assert!(!relative.to_string_lossy().contains('/'));
}
