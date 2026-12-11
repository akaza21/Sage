use std::path::Path;

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, HarnessAdapter, NativeRuntime, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{self, Ask, ReadOnly, WorkspaceWrite},
    contract::{RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::NormalizedPayload,
    lifecycle::{ToolState, TurnState},
    permissions::PermissionDecision,
};
use sage_test_support::temp_dir::TestTempDir;
use serde_json::{Value, json};

use crate::test_support::*;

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
