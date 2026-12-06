use std::{path::PathBuf, sync::Arc};

use sage_acp_core::{
    adapter::{AdapterCommand, EgressResolution, HarnessAdapter},
    prompt::Prompt,
    runtime::RuntimeFactory,
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RequiredText, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;
use serde_json::Value;

use super::{Mapper, frame};
pub use crate::opencode::OPENCODE_OBSERVED_VERSION;
use crate::{OpenCodeBindingRegistration, StandardAcpRuntimeFactory, opencode::OPENCODE_SHIM};

pub struct TempRoot(pub PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn egress_value(egress: &sage_acp_core::adapter::AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).expect("egress json")
}

pub fn ready_runtime(
    root: &TempRoot,
    epoch: u64,
    label: &str,
    version: &str,
) -> sage_acp_core::runtime::NativeRuntime {
    ready_runtime_with_mode(root, epoch, label, version, true, "build")
}

pub fn switching_runtime(
    root: &TempRoot,
    epoch: u64,
    label: &str,
    version: &str,
) -> sage_acp_core::runtime::NativeRuntime {
    ready_runtime_with_mode(root, epoch, label, version, true, "plan")
}

pub fn ready_runtime_with_mode(
    root: &TempRoot,
    epoch: u64,
    label: &str,
    version: &str,
    advertise_build: bool,
    current_mode: &str,
) -> sage_acp_core::runtime::NativeRuntime {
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

pub fn configured_runtime(
    root: &TempRoot,
    epoch: u64,
    label: &str,
    version: &str,
    advertise_build: bool,
    current_mode: &str,
    resources: bool,
) -> sage_acp_core::runtime::NativeRuntime {
    let project_root = ProjectRootAuthority::for_test(
        SageProjectId::parse(format!("project-{label}")).expect("project"),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-{label}")).expect("root"),
        &root.0,
    )
    .expect("project root");
    let mut runtime = Box::new(admitted_factory(root, version, project_root))
        .construct(
            RuntimeEpoch::new(epoch).expect("epoch"),
            SageAgentSessionId::parse(format!("session-{label}")).expect("session"),
        )
        .expect("construct runtime");
    let spec = runtime.launch_spec().expect("launch spec");
    let config = spec
        .environment
        .as_slice()
        .iter()
        .find(|(key, _)| key == "OPENCODE_CONFIG_CONTENT")
        .and_then(|(_, value)| value.to_str())
        .expect("policy config");
    let config: Value = serde_json::from_str(config).expect("policy JSON");
    assert_eq!(config["permission"]["*"], "ask");
    assert_eq!(config["permission"]["read"], "allow");
    let mut inbound = inbound_smoke_frames().into_iter();
    let initialize = runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize command");
    runtime
        .resolve_egress(initialize.into_token(), EgressResolution::Written)
        .expect("initialize written");
    let mut initialize_response = inbound.next().expect("initialize response");
    if resources {
        initialize_response["result"]["agentCapabilities"]["promptCapabilities"] =
            serde_json::json!({"embeddedContext":true});
    }
    runtime
        .ingest(&frame(initialize_response), &Mapper)
        .expect("initialize response");
    let session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\fixture-workspace\opencode\smoke".into(),
            model: None,
        })
        .expect("new session");
    runtime
        .resolve_egress(session.into_token(), EgressResolution::Written)
        .expect("session written");
    let mut session_response = inbound.next().expect("session response");
    let mut options = vec![serde_json::json!({"value":"plan","name":"Plan"})];
    if advertise_build {
        options.push(serde_json::json!({"value":"build","name":"Build"}));
    }
    session_response["result"]["configOptions"] = serde_json::json!([{
        "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
        "currentValue": current_mode,
        "options": options
    }]);
    runtime
        .ingest(&frame(session_response), &Mapper)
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
    root: &TempRoot,
    version: &str,
    project_root: ProjectRootAuthority,
) -> StandardAcpRuntimeFactory {
    let npm = root.0.join("npm");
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
    root: &TempRoot,
    label: &str,
    kind: &str,
    target: Option<&str>,
    access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
) -> sage_acp_core::adapter::AdapterBatch {
    let mut runtime = ready_runtime(root, 37, label, OPENCODE_OBSERVED_VERSION);
    let prompt = runtime
        .command(AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", "run a tool").expect("prompt"),
            client_message_id: RequiredText::new("client", label).expect("client"),
            access_mode,
        })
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
