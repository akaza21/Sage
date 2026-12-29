use std::path::Path;

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, HarnessAdapter, NativeRuntime, test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{Ask, ReadOnly, WorkspaceWrite},
    contract::{RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::ExternalId,
    lifecycle::{ToolState, TurnState},
    permissions::PermissionDecision,
};
use sage_test_support::temp_dir::TestTempDir;
use serde_json::{Value, json};

use crate::test_support::*;

const VERSION: &str = OPENCODE_OBSERVED_VERSION;
const EPOCH: u64 = 38;
const SESSION_ID: &str = "synthetic-session";

fn opencode_root(label: &str) -> TestTempDir {
    let root = TestTempDir::unique_in(
        &sage_test_support::test_paths::temp_dir(),
        &format!("sage-opencode-{label}"),
    );
    std::fs::create_dir_all(&*root).expect("create root");
    root
}

fn ready_opencode(label: &str) -> (TestTempDir, NativeRuntime) {
    let root = opencode_root(label);
    let runtime = ready_runtime(&root, EPOCH, label, VERSION);
    (root, runtime)
}

fn scoped_permission_id(label: &str) -> SageServerRequestId {
    let session = SageAgentSessionId::parse(format!("session-{label}")).expect("session");
    let scoped = crate::runtime::scoped_permission_id(
        &session,
        RuntimeEpoch::new(EPOCH).expect("epoch"),
        "number:0",
    )
    .expect("scoped request");
    SageServerRequestId::parse(scoped.as_str()).expect("durable request")
}

fn send(runtime: &mut NativeRuntime, command: AdapterCommand) -> Value {
    let egress = runtime.command(command).expect("command");
    written(runtime, egress)
}

fn decide(runtime: &mut NativeRuntime, label: &str, decision: PermissionDecision) -> AdapterEgress {
    runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: scoped_permission_id(label),
            decision,
        })
        .expect("permission decision")
}

fn approve(runtime: &mut NativeRuntime, label: &str) {
    let approval = decide(runtime, label, PermissionDecision::AllowOnce);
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

fn update(update: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION_ID,"update":update}})
}

fn tool_call(id: &str, title: &str, kind: &str, status: &str) -> Value {
    update(json!({
        "sessionUpdate":"tool_call","toolCallId":id,"title":title,"kind":kind,
        "status":status,"locations":[],"rawInput":{}
    }))
}

fn path_tool(id: &str, path: &Path) -> Value {
    let path = path.to_str().expect("path");
    json!({"toolCallId":id,"title":path,"kind":"edit","status":"pending",
        "locations":[{"path":path}],"rawInput":{"filepath":path}})
}

fn permission_frame(session: &str, tool_call: Value, options: &[&str]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|option| match *option {
            "once" => json!({"optionId":"once","kind":"allow_once","name":"Allow once"}),
            "always" => json!({"optionId":"always","kind":"allow_always","name":"Always allow"}),
            _ => json!({"optionId":"reject","kind":"reject_once","name":"Reject"}),
        })
        .collect();
    json!({"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{
        "sessionId":session,"toolCall":tool_call,"options":options
    }})
}

fn client_write(id: u64, session: &str, path: &Path, content: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"fs/write_text_file","params":{
        "sessionId":session,"path":path.to_str().expect("path"),"content":content
    }})
}

fn permission_case(root: &Path, label: &str, target: &Path) -> AdapterBatch {
    let mut runtime = ready_runtime(root, EPOCH, label, VERSION);
    send(
        &mut runtime,
        prompt_command("run a tool", label, WorkspaceWrite),
    );
    ingest(
        &mut runtime,
        tool_call("workspace-tool", "tool", "edit", "pending"),
    );
    ingest(
        &mut runtime,
        permission_frame(
            SESSION_ID,
            path_tool("workspace-tool", target),
            &["once", "reject"],
        ),
    )
}

fn ask_edit(label: &str) -> (TestTempDir, NativeRuntime) {
    let (root, mut runtime) = ready_opencode(label);
    send(&mut runtime, prompt_command("edit a file", label, Ask));
    ingest(
        &mut runtime,
        tool_call("ask-tool", "write", "edit", "pending"),
    );
    let tool = path_tool("ask-tool", &root.join("ask-target.txt"));
    let options = ["once", "always", "reject"];
    let permission = ingest(&mut runtime, permission_frame(SESSION_ID, tool, &options));
    assert_asks(&permission);
    (root, runtime)
}

fn outcome(egress: &AdapterEgress) -> Value {
    wire(egress)["result"]["outcome"].clone()
}

fn rejected() -> Value {
    json!({"outcome":"selected","optionId":"reject"})
}

fn assert_asks(batch: &AdapterBatch) {
    assert!(batch.egress().is_empty(), "must not auto-allow");
    assert!(has_card(batch), "must show a card");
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
            &frame(json!({"jsonrpc": "2.0", "id": 2,
                "error": {"code": -32000, "message": "authentication required"}})),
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
fn a_chat_resumes_its_conversation_unless_opencode_twice_fails_to_read_it() {
    let resume = |answers: &[Value]| {
        let root = opencode_root("resume");
        let mut runtime = constructed_runtime(&root, 5, "opencode-resume", VERSION);
        initialize_runtime(&mut runtime);
        let mut initialized = inbound_smoke_frames().remove(0);
        initialized["result"]["agentCapabilities"]["sessionCapabilities"] = json!({"resume": {}});
        ingest(&mut runtime, initialized);
        let resume = AdapterCommand::ResumeSession {
            external_session_id: ExternalId::new("externalSessionId", SESSION_ID).unwrap(),
            native_root: r"C:\fixture-workspace\opencode\resume".into(),
            model: None,
        };
        let mut asked = vec![runtime.command(resume).unwrap()];
        let mut outcome = Err(AdapterRuntimeError::Operation);
        for answer in answers {
            let request = written(&mut runtime, asked.pop().expect("a request"));
            assert_eq!(request["method"], "session/resume");
            assert_eq!(request["params"]["sessionId"], SESSION_ID);
            let mut answer = answer.clone();
            answer["jsonrpc"] = "2.0".into();
            answer["id"] = request["id"].clone();
            outcome = runtime.ingest(&frame(answer), &Mapper).map(|batch| {
                let (events, egress) = batch.into_parts();
                asked = egress;
                events
            });
        }
        outcome
    };
    let failed = |service: &str| {
        let message = "Internal error: OpenCode service failure";
        json!({"error": {"code": -32603, "message": message, "data": {"service": service}}})
    };
    let (read, unread) = (json!({"result": {"configOptions": []}}), failed("session"));
    for answers in [vec![read.clone()], vec![unread.clone(), read]] {
        let events = resume(&answers).unwrap();
        assert!(matches!(
            events[..],
            [AdapterEvent::SessionReady { .. }, ..]
        ));
    }
    let gone = resume(&[unread.clone(), unread]);
    assert!(matches!(gone, Err(AdapterRuntimeError::SessionNotFound)));
    let other = resume(&[failed("config")]);
    assert!(matches!(other, Err(AdapterRuntimeError::Frame)));
}

#[test]
fn an_admitted_opencode_turn_cancels_through_the_standard_acp_notification() {
    let (_root, mut runtime) = ready_opencode("opencode-cancel");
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
        json!({"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "cancelled"}}),
    );

    assert!(has_turn(settled.events(), TurnState::Cancelled));
}

#[test]
fn read_only_opencode_declines_the_real_binary_write_permission_request() {
    let (_root, mut runtime) = ready_opencode("opencode-permission");
    let first = prompt_command("Create x2.txt", "readonly-write", ReadOnly);
    assert_eq!(send(&mut runtime, first)["method"], "session/prompt");
    let id = "call_function_m2pmbkrdd3p8_1";
    ingest(&mut runtime, tool_call(id, "write", "edit", "pending"));
    let tool = json!({"toolCallId":id,"title":"x2.txt","kind":"edit","status":"pending",
        "locations":[],"rawInput":{}});
    let permission = ingest(
        &mut runtime,
        permission_frame(SESSION_ID, tool, &["once", "reject"]),
    );
    assert_eq!(permission.egress().len(), 1);
    assert_eq!(wire(&permission.egress()[0])["id"], 0);
    assert_eq!(outcome(&permission.egress()[0]), rejected());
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
fn workspace_write_auto_allows_an_inside_edit_once() {
    let root = opencode_root("inside");
    let path = root.join("inside.txt");
    assert!(!path.exists(), "this is a new-file request");
    let permission = permission_case(&root, "workspace-inside", &path);
    assert!(!has_card(&permission));
    assert_eq!(permission.egress().len(), 1);
    let selected = outcome(&permission.egress()[0]);
    assert_eq!(selected["outcome"], "selected");
    assert_eq!(selected["optionId"], "once");
}

#[test]
fn workspace_write_never_approves_an_edit_for_a_foreign_session() {
    let (root, mut runtime) = ready_opencode("workspace-foreign");
    send(
        &mut runtime,
        prompt_command("edit", "workspace-foreign", WorkspaceWrite),
    );
    ingest(
        &mut runtime,
        tool_call("foreign-tool", "write", "edit", "pending"),
    );
    let tool = path_tool("foreign-tool", &root.join("inside.txt"));
    let request = permission_frame("foreign-session", tool, &["once"]);
    let result = runtime.ingest(&frame(request), &Mapper);
    assert!(
        result.is_err(),
        "foreign session must never receive automatic approval"
    );
}

#[test]
fn workspace_write_asks_before_an_edit_outside_the_project() {
    let root = opencode_root("outside");
    let sibling = root.parent().expect("parent").join("outside.txt");
    let traversal = root.join("..").join("outside.txt");
    for path in [sibling, traversal] {
        let permission = permission_case(&root, "workspace-outside", &path);
        assert_asks(&permission);
    }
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
    assert_asks(&permission_case(&root, "workspace-junction", &path));
}

#[test]
fn ask_mode_approval_sends_allow_once_and_accepts_the_tool_completion() {
    let (root, mut runtime) = ask_edit("ask-allow");
    let selected = decide(&mut runtime, "ask-allow", PermissionDecision::AllowOnce);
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
fn client_write_lands_once_and_only_at_the_approved_target() {
    let (root, mut runtime) = ask_edit("client-write-refusal");
    let target = root.join("ask-target.txt");
    let other = root.join("other.txt");
    for (id, session, path) in [
        (3, "wrong-session", target.as_path()),
        (4, SESSION_ID, other.as_path()),
        (5, SESSION_ID, target.as_path()),
    ] {
        let response = ingest(&mut runtime, client_write(id, session, path, "NO"));
        assert!(wire(&response.egress()[0])["error"].is_object());
        assert!(has_error(response.events(), None));
        assert!(!path.exists());
    }
    approve(&mut runtime, "client-write-refusal");
    let oversized = "X".repeat(512 * 1024 + 1);
    for (id, path, content, code) in [
        (10, &target, oversized.as_str(), -32602),
        (11, &other, "NO", -32000),
    ] {
        let refused = ingest(&mut runtime, client_write(id, SESSION_ID, path, content));
        assert_eq!(wire(&refused.egress()[0])["error"]["code"], code);
    }
    assert!(!target.exists());
    let landed = ingest(&mut runtime, client_write(6, SESSION_ID, &target, "YES"));
    assert_eq!(wire(&landed.egress()[0])["id"], 6);
    assert_eq!(wire(&landed.egress()[0])["result"], json!({}));
    queue_then_write(&mut runtime, &landed);
    let replay = ingest(&mut runtime, client_write(7, SESSION_ID, &target, "REPLAY"));
    assert!(wire(&replay.egress()[0])["error"].is_object());
    assert_eq!(std::fs::read_to_string(target).expect("target"), "YES");
    assert!(!other.exists());
}

#[test]
fn stopping_a_turn_answers_its_open_question_as_cancelled() {
    let (_root, mut runtime) = ask_edit("ask-stop");
    let stopped = runtime
        .cancel_permission(&scoped_permission_id("ask-stop"))
        .expect("stopped question")
        .expect("answer");
    assert_eq!(outcome(&stopped), json!({"outcome":"cancelled"}));
}

#[test]
fn ask_mode_denial_rejects_only_this_action_and_leaves_the_target_absent() {
    let (root, mut runtime) = ask_edit("ask-deny");
    let denied = decide(&mut runtime, "ask-deny", PermissionDecision::DENY);
    assert_eq!(outcome(&denied), rejected());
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
    let (_root, mut runtime) = ready_opencode("opencode-unsafe");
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
            .any(|egress| wire(egress)["method"] == "session/cancel")
    );
}

#[test]
fn a_new_session_keeps_the_model_it_started_with_as_its_default() {
    let (_root, mut runtime) = ready_opencode("default-model");
    let update = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": SESSION_ID, "update": {
            "sessionUpdate": "config_option_update", "configOptions": [model_option("other")]
        }}
    });
    ingest(&mut runtime, update);
    let config = runtime.session_config().expect("config");
    let model = &config.config_options.as_slice()[0];
    assert_eq!(
        serde_json::to_value(model).expect("json")["currentValue"],
        "other"
    );
    let default = model.default_value.as_ref().map(|value| value.as_str());
    assert_eq!(default, Some("own"));
}
