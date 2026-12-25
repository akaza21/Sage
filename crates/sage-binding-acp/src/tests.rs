use std::{fs, path::Path, sync::Arc};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_project::ProjectRootAuthority;
use sage_test_support::temp_dir::TestTempDir;

use super::{
    admission::{
        AdmittedStandardAcpBinding, StandardAcpAdmissionError, StandardAcpArtifact,
        StandardAcpCandidate, admit,
    },
    launch::AcpLaunchAuthority,
    profile::{StandardAcpProfile, profile_for},
};
use crate::test_support::*;

fn admitted(
    profile: &'static StandardAcpProfile,
    program: &Path,
    byte_len: u64,
    version: &str,
) -> Result<Arc<AdmittedStandardAcpBinding>, StandardAcpAdmissionError> {
    let candidate = StandardAcpCandidate {
        runtime: StandardAcpArtifact {
            sha256: sage_acp_core::sha256_file(program).expect("hash program"),
            path: program.to_owned(),
            byte_len,
        },
        reported_version: version.into(),
    };
    admit(profile, candidate)
}

#[test]
fn an_admitted_program_starts_as_itself_until_it_changes() {
    let folder = TestTempDir::new_canonical("sage-opencode-launch");
    let program = folder.join(if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    });
    fs::write(&program, b"native-opencode").expect("write program");
    let profile = profile_for("opencode").expect("OpenCode profile");
    let wrong_size = admitted(profile, &program, 1, OPENCODE_OBSERVED_VERSION);
    assert_eq!(wrong_size.err(), Some(StandardAcpAdmissionError::Drift));

    let binding = admitted(profile, &program, 15, OPENCODE_OBSERVED_VERSION).expect("binding");
    let root = ProjectRootAuthority::for_test(
        SageProjectId::parse("project-launch").expect("project"),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-launch").expect("root"),
        &folder,
    );
    let environment = sage_acp_core::BoundedEnvironment::new(Vec::new()).expect("environment");
    let spec = AcpLaunchAuthority::from_admitted_binding(&binding, 10, environment)
        .expect("authority")
        .into_launch_spec(root.expect("project root"))
        .expect("launch spec");
    assert_eq!(spec.artifact.canonical_absolute_path, program);
    assert_eq!(spec.fixed_args.as_slice(), [std::ffi::OsStr::new("acp")]);

    fs::write(&program, b"changed-opencode").expect("change program");
    assert!(binding.revalidate().is_err());
}

#[cfg(windows)]
#[test]
fn a_user_named_batch_file_is_refused_as_a_direct_launch() {
    let folder = TestTempDir::new_canonical("sage-standard-acp-cmd");
    let profile = &super::custom::CUSTOM_PROFILES[0];
    let refused = Some(StandardAcpAdmissionError::Path);
    for (name, error) in [
        ("agent.cmd", refused),
        ("agent.bat", refused),
        ("agent.EXE", None),
    ] {
        let program = folder.join(name);
        fs::write(&program, b"agent").expect("write program");
        assert_eq!(admitted(profile, &program, 5, "").err(), error, "{name}");
    }
}
