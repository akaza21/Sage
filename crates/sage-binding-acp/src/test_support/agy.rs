use std::{
    any::Any,
    path::{Path, PathBuf},
    sync::Arc,
};

use sage_acp_core::{
    AdapterCommand, AdapterEvent, HarnessAdapter, McpAdmission, NativeRuntime, RuntimeFactory,
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;
use serde_json::{Value, json};

use super::{SESSION, ingest, written};
use crate::{
    AntigravityBindingRegistration, StandardAcpRuntimeFactory,
    custom_executable::write_test_executable,
};

pub struct AgyM3Fixture {
    pub root: PathBuf,
    pub runtime: NativeRuntime,
    pub(crate) _guard: Option<Box<dyn Any + Send + Sync>>,
}

pub fn make_agy_fixture_in(
    label: &str,
    base: &Path,
    _extra_roots: usize,
    mcp: McpAdmission,
) -> AgyM3Fixture {
    make_agy_fixture_with_access(label, base, mcp, false)
}

pub fn make_agy_fixture_with_access(
    label: &str,
    base: &Path,
    mcp: McpAdmission,
    full_access: bool,
) -> AgyM3Fixture {
    let root = base.join("primary");
    std::fs::create_dir_all(&root).expect("primary root");
    let root = root.canonicalize().expect("canonical primary");
    let exe_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let executable = root.join(exe_name);
    write_test_executable(&executable, b"synthetic-agy-m3");

    let registration = Arc::new(AntigravityBindingRegistration::admitted_for_test(
        &executable,
        "1.5.19",
    ));
    let binding = registration.admitted().expect("admitted");
    let project_id = SageProjectId::parse(format!("project-m3-{label}")).unwrap();
    let project_root = ProjectRootAuthority::for_test(
        project_id,
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-m3-{label}-0")).unwrap(),
        &root,
    )
    .expect("primary authority");

    let factory = StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
        registration,
        binding,
        project_root,
        Vec::new(),
        mcp,
    )
    .with_full_access(full_access)
    .with_agent_home(base.canonicalize().expect("canonical home"));
    let runtime = Box::new(factory)
        .construct(
            RuntimeEpoch::new(1).unwrap(),
            SageAgentSessionId::parse(format!("session-m3-{label}")).unwrap(),
        )
        .expect("construct");

    AgyM3Fixture {
        root,
        runtime,
        _guard: None,
    }
}

pub fn initialize_agy(fix: &mut AgyM3Fixture, advertise_additional_dirs: bool) {
    let init = fix
        .runtime
        .command(AdapterCommand::Initialize)
        .expect("init");
    written(&mut fix.runtime, init);
    let mut session_caps = json!({"load": {}, "resume": {}, "list": {}, "close": {}});
    if advertise_additional_dirs {
        session_caps["additionalDirectories"] = json!({});
    }
    let batch = ingest(
        &mut fix.runtime,
        json!({"jsonrpc": "2.0", "id": 1, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": { "embeddedContext": true, "image": true },
                "sessionCapabilities": session_caps
            }
        }}),
    );
    assert!(matches!(
        batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));
}

pub fn init_and_open(fix: &mut AgyM3Fixture, advertise_additional_dirs: bool) -> Value {
    initialize_agy(fix, advertise_additional_dirs);
    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    let sent = written(&mut fix.runtime, open);
    let ready = ingest(
        &mut fix.runtime,
        json!({"jsonrpc": "2.0", "id": 2, "result": {
            "sessionId": SESSION,
            "modes": {
                "currentModeId": "default",
                "availableModes": [
                    { "id": "default", "name": "Ask" },
                    { "id": "accept-edits", "name": "Accept edits" },
                    { "id": "auto", "name": "Auto" },
                    { "id": "plan", "name": "Plan" }
                ]
            }
        }}),
    );
    assert!(
        ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    sent
}
