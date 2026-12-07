mod agy;
mod opencode;

pub use agy::*;
pub use opencode::*;
use sage_acp_core::{
    adapter::{
        AdapterCommand, AdapterEgress, AdapterEvent, EgressResolution, HarnessAdapter,
        ResourceMapper,
    },
    custom_agent::CustomAcpAgent,
    runtime::{NativeRuntime, RuntimeFactory},
    transport::{Frame, IncrementalFrameDecoder},
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;
use serde_json::{Value, json};
use std::{
    any::Any,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{CustomAcpRegistration, StandardAcpRuntimeFactory};

pub const SESSION: &str = "agent-session-1";

pub struct Fixture {
    pub root: PathBuf,
    pub registration: Arc<CustomAcpRegistration>,
    pub runtime: NativeRuntime,
    _guard: Option<Box<dyn Any + Send + Sync>>,
}

pub struct Mapper;

impl ResourceMapper for Mapper {
    fn map_existing(
        &self,
        _: &str,
    ) -> Result<
        sage_acp_protocol::intent::SafeResourceRef,
        sage_acp_protocol::intent::UnavailableResourceReason,
    > {
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
    }
}

pub fn frame(value: Value) -> Frame {
    let mut bytes = serde_json::to_vec(&value).expect("json");
    bytes.push(b'\n');
    let mut decoder = IncrementalFrameDecoder::new();
    let mut decoded = None;
    for chunk in bytes.chunks(8_192) {
        let next = decoder.push_chunk(chunk).expect("frame");
        assert!(decoded.is_none());
        decoded = next.or(decoded);
    }
    decoded.expect("complete frame")
}

pub fn wire(egress: &AdapterEgress) -> Value {
    serde_json::from_slice(egress.frame().payload()).expect("egress json")
}

pub fn written(runtime: &mut NativeRuntime, egress: AdapterEgress) -> Value {
    let value = wire(&egress);
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .expect("written");
    value
}

pub fn custom_runtime_in(label: &str, root: &Path) -> Fixture {
    let executable = root.join("agent.exe");
    crate::custom_executable::write_test_executable(&executable, b"scripted agent");
    let registration = Arc::new(CustomAcpRegistration::startup(1).expect("slot"));
    registration.apply(Some(&CustomAcpAgent {
        id: "custom-acp-1".into(),
        name: "Scripted agent".into(),
        executable: executable.to_string_lossy().into_owned(),
        args: Vec::new(),
        env: Vec::new(),
    }));
    let binding = registration.admitted().expect("admitted");
    let project_root = ProjectRootAuthority::for_test(
        SageProjectId::parse(format!("project-{label}")).unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-{label}")).unwrap(),
        root,
    )
    .expect("project root");
    let runtime = Box::new(StandardAcpRuntimeFactory::from_admitted_binding(
        Arc::clone(&registration) as _,
        binding,
        project_root,
    ))
    .construct(
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse(format!("session-{label}")).unwrap(),
    )
    .expect("runtime");
    Fixture {
        root: root.to_path_buf(),
        registration,
        runtime,
        _guard: None,
    }
}

#[cfg(test)]
pub fn custom_runtime(label: &str) -> Fixture {
    let dir = sage_test_support::temp_dir::TestTempDir::new_canonical(&format!(
        "sage-custom-runtime-{label}"
    ));
    let mut fixture = custom_runtime_in(label, dir.path());
    fixture._guard = Some(Box::new(dir));
    fixture
}

pub fn initialize(fixture: &mut Fixture, agent_capabilities: Value, auth_methods: Value) -> Value {
    let request = fixture
        .runtime
        .command(AdapterCommand::Initialize)
        .expect("initialize");
    let request = written(&mut fixture.runtime, request);
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 1, "result": {
                "protocolVersion": 1,
                "agentCapabilities": agent_capabilities,
                "authMethods": auth_methods
            }})),
            &Mapper,
        )
        .expect("initialize response");
    assert!(matches!(batch.events(), [AdapterEvent::Initialized { .. }]));
    request
}

pub fn open_session(fixture: &mut Fixture) -> Value {
    let request = fixture
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fixture.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    written(&mut fixture.runtime, request)
}

pub fn ready(fixture: &mut Fixture, id: u64) {
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": SESSION}})),
            &Mapper,
        )
        .expect("session");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::SessionReady { loaded: false, .. }]
    ));
}

pub fn running_in(label: &str, root: &Path) -> Fixture {
    let mut fixture = custom_runtime_in(label, root);
    initialize(&mut fixture, json!({}), json!([]));
    open_session(&mut fixture);
    ready(&mut fixture, 2);
    fixture
}

#[cfg(test)]
pub fn running(label: &str) -> Fixture {
    let mut fixture = custom_runtime(label);
    initialize(&mut fixture, json!({}), json!([]));
    open_session(&mut fixture);
    ready(&mut fixture, 2);
    fixture
}
