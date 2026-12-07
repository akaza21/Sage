use std::{path::Path, sync::Arc};

use sage_acp_core::{
    adapter::{AdapterCommand, EgressResolution, HarnessAdapter},
    runtime::{NativeRuntime, RuntimeFactory},
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;
use serde_json::Value;

use super::{Mapper, frame};
pub use crate::opencode::OPENCODE_OBSERVED_VERSION;
use crate::{OpenCodeBindingRegistration, StandardAcpRuntimeFactory, opencode::OPENCODE_SHIM};

pub fn egress_value(egress: &sage_acp_core::adapter::AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).expect("egress json")
}

pub fn ready_runtime(root: &Path, epoch: u64, label: &str, version: &str) -> NativeRuntime {
    ready_runtime_with_mode(root, epoch, label, version, true, "build")
}

pub fn switching_runtime(root: &Path, epoch: u64, label: &str, version: &str) -> NativeRuntime {
    ready_runtime_with_mode(root, epoch, label, version, true, "plan")
}

pub fn ready_runtime_with_mode(
    root: &Path,
    epoch: u64,
    label: &str,
    version: &str,
    advertise_build: bool,
    current_mode: &str,
) -> NativeRuntime {
    configured_runtime(
        root,
        epoch,
        label,
        version,
        advertise_build,
        current_mode,
        false,
    )
}

pub fn constructed_runtime(root: &Path, epoch: u64, label: &str, version: &str) -> NativeRuntime {
    let project_root = ProjectRootAuthority::for_test(
        SageProjectId::parse(format!("project-{label}")).expect("project"),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-{label}")).expect("root"),
        root,
    )
    .expect("project root");
    Box::new(admitted_factory(root, version, project_root))
        .construct(
            RuntimeEpoch::new(epoch).expect("epoch"),
            SageAgentSessionId::parse(format!("session-{label}")).expect("session"),
        )
        .expect("construct runtime")
}

pub fn policy_config(runtime: &mut NativeRuntime) -> Value {
    let spec = runtime.launch_spec().expect("launch spec");
    let config = spec
        .environment
        .as_slice()
        .iter()
        .find(|(key, _)| key == "OPENCODE_CONFIG_CONTENT")
        .map(|(_, value)| value.to_str().expect("UTF-8 config"))
        .expect("Sage policy config");
    serde_json::from_str(config).expect("policy JSON")
}

pub fn initialize_runtime(runtime: &mut NativeRuntime) {
    let initialize = runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize command");
    runtime
        .resolve_egress(initialize.into_token(), EgressResolution::Written)
        .expect("initialize written");
}

pub fn open_session_command(runtime: &mut NativeRuntime, native_root: &str) {
    let session = runtime
        .command(AdapterCommand::NewSession {
            native_root: native_root.into(),
            model: None,
        })
        .expect("new session");
    runtime
        .resolve_egress(session.into_token(), EgressResolution::Written)
        .expect("session written");
}

pub fn mode_session_response(mut response: Value, current_mode: &str, options: &[&str]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|value| {
            let name = if *value == "plan" { "Plan" } else { "Build" };
            serde_json::json!({"value": value, "name": name})
        })
        .collect();
    response["result"]["configOptions"] = serde_json::json!([{
        "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
        "currentValue": current_mode,
        "options": options
    }]);
    response
}

pub fn configured_runtime(
    root: &Path,
    epoch: u64,
    label: &str,
    version: &str,
    advertise_build: bool,
    current_mode: &str,
    resources: bool,
) -> NativeRuntime {
    let mut runtime = constructed_runtime(root, epoch, label, version);
    let config = policy_config(&mut runtime);
    assert_eq!(config["permission"]["*"], "ask");
    assert_eq!(config["permission"]["read"], "allow");
    let mut inbound = inbound_smoke_frames().into_iter();
    initialize_runtime(&mut runtime);
    let mut initialize_response = inbound.next().expect("initialize response");
    if resources {
        initialize_response["result"]["agentCapabilities"]["promptCapabilities"] =
            serde_json::json!({"embeddedContext":true});
    }
    runtime
        .ingest(&frame(initialize_response), &Mapper)
        .expect("initialize response");
    open_session_command(&mut runtime, r"C:\fixture-workspace\opencode\smoke");
    let options: &[&str] = if advertise_build {
        &["plan", "build"]
    } else {
        &["plan"]
    };
    let session_response = inbound.next().expect("session response");
    runtime
        .ingest(
            &frame(mode_session_response(
                session_response,
                current_mode,
                options,
            )),
            &Mapper,
        )
        .expect("session response");
    runtime
}

pub fn inbound_smoke_frames() -> Vec<Value> {
    include_str!("../../../../src-tauri/tests/fixtures/harness-traces/opencode/smoke/frames.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("fixture record"))
        .filter(|record| record["direction"] == "in")
        .map(|record| record["frame"].clone())
        .collect()
}

pub fn admitted_factory(
    root: &Path,
    version: &str,
    project_root: ProjectRootAuthority,
) -> StandardAcpRuntimeFactory {
    let npm = root.join("npm");
    let runtime = npm
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode.exe");
    std::fs::create_dir_all(runtime.parent().expect("runtime parent")).expect("create layout");
    std::fs::write(&runtime, b"synthetic-opencode").expect("write runtime");
    std::fs::write(
        npm.join("node_modules").join("opencode-ai").join("package.json"),
        format!(
            r#"{{"name":"opencode-ai","version":"{version}","bin":{{"opencode":"./bin/opencode.exe"}}}}"#
        ),
    )
    .expect("write manifest");
    let shim = npm.join(OPENCODE_SHIM);
    std::fs::write(&shim, b"synthetic-shim").expect("write shim");
    let registration = Arc::new(OpenCodeBindingRegistration::admitted_for_test(
        &shim, version,
    ));
    let binding = registration.admitted().expect("admitted binding");
    StandardAcpRuntimeFactory::from_admitted_binding(registration, binding, project_root)
}

pub fn workspace_permission_case(
    root: &Path,
    label: &str,
    kind: &str,
    target: Option<&str>,
    access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
) -> sage_acp_core::adapter::AdapterBatch {
    let mut runtime = ready_runtime(root, 37, label, OPENCODE_OBSERVED_VERSION);
    let prompt = runtime
        .command(sage_acp_core::test_support::prompt_command(
            "run a tool",
            label,
            access_mode,
        ))
        .expect("prompt command");
    runtime
        .resolve_egress(prompt.into_token(), EgressResolution::Written)
        .expect("prompt written");
    runtime
        .ingest(
            &frame(serde_json::json!({
                "jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"synthetic-session","update":{
                        "sessionUpdate":"tool_call","toolCallId":"workspace-tool",
                        "title":"tool","kind":kind,"status":"pending","locations":[],"rawInput":{}
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool call");
    let locations = target.map_or(
        serde_json::json!([]),
        |path| serde_json::json!([{"path":path}]),
    );
    let raw_input = target.map_or(
        serde_json::json!({"command":"pwd"}),
        |path| serde_json::json!({"filepath":path}),
    );
    runtime
        .ingest(
            &frame(serde_json::json!({
                "jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{
                    "sessionId":"synthetic-session",
                    "toolCall":{"toolCallId":"workspace-tool","title":"tool","kind":kind,
                        "status":"pending","locations":locations,"rawInput":raw_input},
                    "options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},
                        {"optionId":"reject","kind":"reject_once","name":"Reject"}]
                }
            })),
            &Mapper,
        )
        .expect("permission request")
}
