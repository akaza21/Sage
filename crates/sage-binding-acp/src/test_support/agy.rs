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

use super::{Mapper, SESSION, frame, written};
use crate::{
    AntigravityBindingRegistration, StandardAcpRuntimeFactory,
    custom_executable::write_test_executable,
};

pub struct AgyM3Fixture {
    pub root: PathBuf,
    pub extra_roots: Vec<PathBuf>,
    pub runtime: NativeRuntime,
    _cleanup: Option<Box<dyn Any + Send + Sync>>,
}

#[cfg(test)]
pub fn make_agy_fixture(label: &str, extra_count: usize, mcp: McpAdmission) -> AgyM3Fixture {
    let base = sage_test_support::temp_dir::TestTempDir::new(&format!("sage-agy-m3-{label}"));
    let mut fix = make_agy_fixture_in(label, base.path(), extra_count, mcp);
    fix._cleanup = Some(Box::new(base));
    fix
}

#[cfg(test)]
pub fn make_agy_fixture_with_client_read(
    label: &str,
    extra_count: usize,
    mcp: McpAdmission,
) -> AgyM3Fixture {
    static READ_ENABLED_PROFILE: std::sync::LazyLock<crate::StandardAcpProfile> =
        std::sync::LazyLock::new(|| {
            let mut profile = *crate::profile_for("antigravity").expect("antigravity profile");
            profile.client_capabilities.read_text_file = true;
            profile
        });
    let base = sage_test_support::temp_dir::TestTempDir::new(&format!("sage-agy-m3-{label}"));
    let mut fix = make_agy_fixture_in_with_profile(
        label,
        base.path(),
        extra_count,
        mcp,
        Some(&*READ_ENABLED_PROFILE),
    );
    fix._cleanup = Some(Box::new(base));
    fix
}

pub fn make_agy_fixture_in(
    label: &str,
    base: &Path,
    extra_count: usize,
    mcp: McpAdmission,
) -> AgyM3Fixture {
    make_agy_fixture_in_with_profile(label, base, extra_count, mcp, None)
}

fn make_agy_fixture_in_with_profile(
    label: &str,
    base: &Path,
    extra_count: usize,
    mcp: McpAdmission,
    profile_override: Option<&'static crate::StandardAcpProfile>,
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
        project_id.clone(),
        ProjectGeneration::ZERO,
        SageRootId::parse(format!("root-m3-{label}-0")).unwrap(),
        &root,
    )
    .expect("primary authority");

    let mut extra_roots = Vec::new();
    let mut extra_authorities = Vec::new();
    for idx in 0..extra_count {
        let extra = base.join(format!("extra-{idx}"));
        std::fs::create_dir_all(&extra).expect("extra root");
        let extra = extra.canonicalize().expect("canonical extra");
        let authority = ProjectRootAuthority::for_test(
            project_id.clone(),
            ProjectGeneration::ZERO,
            SageRootId::parse(format!("root-m3-{label}-{}", idx + 1)).unwrap(),
            &extra,
        )
        .expect("extra authority");
        extra_roots.push(extra);
        extra_authorities.push(authority);
    }

    let factory = StandardAcpRuntimeFactory::with_mcp_and_additional_roots(
        registration,
        binding,
        project_root,
        extra_authorities,
        mcp,
    );
    let epoch = RuntimeEpoch::new(1).unwrap();
    let session_id = SageAgentSessionId::parse(format!("session-m3-{label}")).unwrap();
    let runtime = match profile_override {
        Some(profile) => {
            #[cfg(test)]
            {
                factory.construct_with_profile(profile, epoch, session_id)
            }
            #[cfg(not(test))]
            {
                let _ = profile;
                Box::new(factory)
                    .construct(epoch, session_id)
                    .expect("construct")
            }
        }
        None => Box::new(factory)
            .construct(epoch, session_id)
            .expect("construct"),
    };

    AgyM3Fixture {
        root,
        extra_roots,
        runtime,
        _cleanup: None,
    }
}

pub fn init_and_open(fix: &mut AgyM3Fixture, advertise_additional_dirs: bool) -> Value {
    let init = fix
        .runtime
        .command(AdapterCommand::Initialize)
        .expect("init");
    written(&mut fix.runtime, init);
    let mut session_caps = json!({
        "load": {},
        "resume": {},
        "list": {},
        "close": {}
    });
    if advertise_additional_dirs {
        session_caps["additionalDirectories"] = json!({});
    }
    let batch = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "embeddedContext": true, "image": true },
                        "sessionCapabilities": session_caps
                    }
                }
            })),
            &Mapper,
        )
        .expect("init reply");
    assert!(matches!(
        batch.events()[0],
        AdapterEvent::Initialized { .. }
    ));

    let open = fix
        .runtime
        .command(AdapterCommand::NewSession {
            native_root: fix.root.to_string_lossy().into_owned(),
            model: None,
        })
        .expect("new session");
    let sent = written(&mut fix.runtime, open);
    let ready = fix
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "sessionId": SESSION,
                    "modes": {
                        "currentModeId": "default",
                        "availableModes": [
                            { "id": "default", "name": "Ask" },
                            { "id": "accept-edits", "name": "Accept Edits" }
                        ]
                    }
                }
            })),
            &Mapper,
        )
        .expect("session ready");
    assert!(
        ready
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::SessionReady { loaded: false, .. }))
    );
    sent
}

pub fn send_commands(fix: &mut AgyM3Fixture, names: &[&str]) {
    let commands: Vec<Value> = names
        .iter()
        .map(|name| json!({"name": name, "description": format!("Run /{name}")}))
        .collect();
    fix.runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": commands
                    }
                }
            })),
            &Mapper,
        )
        .expect("commands update");
}
