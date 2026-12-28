use std::{path::Path, sync::Arc};

use sage_acp_core::{
    AdapterCommand, EgressResolution, HarnessAdapter, NativeRuntime, RuntimeFactory,
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;
use serde_json::Value;

use super::ingest;
pub use crate::opencode::OPENCODE_OBSERVED_VERSION;
use crate::{OpenCodeBindingRegistration, StandardAcpRuntimeFactory};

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

pub fn model_option(current: &str) -> Value {
    serde_json::json!({
        "id": "model", "name": "Model", "category": "model", "type": "select",
        "currentValue": current,
        "options": [{"value": "own", "name": "Own"}, {"value": "other", "name": "Other"}]
    })
}

pub fn ready_runtime(root: &Path, epoch: u64, label: &str, version: &str) -> NativeRuntime {
    let mut runtime = constructed_runtime(root, epoch, label, version);
    let mut inbound = inbound_smoke_frames().into_iter();
    initialize_runtime(&mut runtime);
    ingest(&mut runtime, inbound.next().expect("initialize response"));
    open_session_command(&mut runtime, r"C:\fixture-workspace\opencode\smoke");
    let mut session = inbound.next().expect("session response");
    session["result"]["configOptions"] = serde_json::json!([{
        "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
        "currentValue": "build",
        "options": [{"value": "plan", "name": "Plan"}, {"value": "build", "name": "Build"}]
    }, model_option("own")]);
    ingest(&mut runtime, session);
    runtime
}

pub fn inbound_smoke_frames() -> Vec<Value> {
    include_str!("../../../../tests/fixtures/harness-traces/opencode/smoke/frames.jsonl")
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
    std::fs::create_dir_all(root).expect("create root");
    let program = root.join(if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    });
    std::fs::write(&program, b"synthetic-opencode").expect("write runtime");
    let registration = Arc::new(OpenCodeBindingRegistration::admitted_for_test(
        &program, version,
    ));
    let binding = registration.admitted().expect("admitted binding");
    StandardAcpRuntimeFactory::from_admitted_binding(registration, binding, project_root)
}
