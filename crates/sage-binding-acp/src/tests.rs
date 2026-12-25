use std::{fs, path::PathBuf};

use super::{
    admission::{StandardAcpArtifact, StandardAcpCandidate, admit},
    handshake::{StandardAcpHandshake, StandardAcpHandshakeError},
    launch::AcpLaunchAuthority,
    profile::profile_for,
};
use sage_acp_core::BoundedEnvironment;
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_project::ProjectRootAuthority;

fn artifact(path: PathBuf) -> StandardAcpArtifact {
    let sha256 = sage_acp_core::sha256_file(&path).expect("hash artifact");
    let byte_len = fs::metadata(&path).expect("artifact metadata").len();
    StandardAcpArtifact {
        path,
        sha256,
        byte_len,
    }
}

#[test]
fn every_profile_offers_remediation() {
    for profile in super::PROFILES {
        assert!(!profile.remediation.is_empty());
        assert!(profile.remediation.len() <= 512);
    }
}

#[test]
fn admission_refuses_a_runtime_whose_recorded_size_does_not_match() {
    let root = std::env::temp_dir().join(format!("sage-standard-acp-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create root");
    let runtime_path = root.join("opencode.exe");
    fs::write(&runtime_path, b"runtime").expect("write runtime");
    let mut runtime = artifact(runtime_path);
    runtime.byte_len = runtime.byte_len.saturating_add(1);
    let candidate = StandardAcpCandidate {
        runtime,
        reported_version: "1.18.21".into(),
    };

    assert!(
        admit(
            profile_for("opencode").expect("OpenCode profile"),
            candidate
        )
        .is_err()
    );
    fs::remove_dir_all(root).expect("remove root");
}

#[test]
fn an_admitted_program_starts_as_itself_until_it_changes() {
    let root = sage_test_support::TestTempDir::new("sage-opencode-launch");
    let runtime = root.canonicalize().expect("root").join(if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    });
    fs::write(&runtime, b"native-opencode").expect("write runtime");
    let binding = admit(
        profile_for("opencode").expect("OpenCode profile"),
        StandardAcpCandidate {
            runtime: artifact(runtime.clone()),
            reported_version: "1.18.21".into(),
        },
    )
    .expect("admit binding");
    let project_root = ProjectRootAuthority::for_test(
        SageProjectId::parse("project-standard-acp-admitted").expect("project"),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-standard-acp-admitted").expect("root"),
        root.path(),
    )
    .expect("project root");
    let spec = AcpLaunchAuthority::from_admitted_binding(
        &binding,
        10,
        BoundedEnvironment::new(Vec::new()).expect("environment"),
    )
    .expect("authority")
    .into_launch_spec(project_root)
    .expect("launch spec");
    assert_eq!(spec.artifact.canonical_absolute_path, runtime);
    assert_eq!(spec.fixed_args.as_slice(), [std::ffi::OsStr::new("acp")]);

    fs::write(&runtime, b"changed-opencode").expect("change runtime");
    assert!(binding.revalidate().is_err());
}

#[test]
fn generic_runtime_maps_standard_auth_refusal_without_a_harness_branch() {
    let profile = profile_for("opencode").expect("OpenCode profile");
    let mut runtime = StandardAcpHandshake::new(profile);
    runtime.initialize().expect("initialize request");
    runtime
        .accept_initialize(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "protocolVersion": 1 }
        }))
        .expect("initialize response");
    runtime
        .new_session("C:/Sage-build/acp-probe")
        .expect("session request");
    assert_eq!(
        runtime.accept_new_session(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "error": { "code": -32000, "message": "Authentication required" }
        })),
        Err(StandardAcpHandshakeError::SignInRequired)
    );
}

#[cfg(windows)]
#[test]
fn a_user_named_batch_file_is_refused_as_a_direct_launch() {
    let root = std::env::temp_dir().join(format!("sage-standard-acp-cmd-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create root");
    let profile = super::custom::CUSTOM_PROFILES
        .first()
        .expect("custom profile");
    let admitted = |name: &str| {
        let path = root.join(name);
        fs::write(&path, b"agent").expect("write agent");
        admit(
            profile,
            StandardAcpCandidate {
                runtime: artifact(path),
                reported_version: String::new(),
            },
        )
        .map(|_| ())
    };
    assert_eq!(
        admitted("agent.cmd"),
        Err(super::StandardAcpAdmissionError::Path)
    );
    assert_eq!(
        admitted("agent.bat"),
        Err(super::StandardAcpAdmissionError::Path)
    );
    assert_eq!(admitted("agent.EXE"), Ok(()));
    fs::remove_dir_all(root).expect("remove root");
}
