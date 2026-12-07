use std::{path::Path, sync::Arc};

use sage_acp_core::{
    adapter::{AdapterEvent, HarnessAdapter},
    characterisation::ANTIGRAVITY_TESTED_VERSION,
    harness_discovery::InstalledHarness,
};
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sage_binding_acp::{
    ANTIGRAVITY_BINDING_ID, OpenCodeBindingRegistration, custom_executable::write_test_executable,
    test_support::*,
};

use sage_test_support::temp_dir::TestTempDir;

fn temp_root() -> std::path::PathBuf {
    sage_test_support::test_paths::temp_dir()
}

fn scratch_dir(prefix: &str) -> TestTempDir {
    let dir = TestTempDir::unique_in(&temp_root(), prefix);
    std::fs::create_dir_all(&dir).expect("create root");
    dir
}

#[test]
fn characterisation_distinguishes_tested_newer_and_earlier_admitted_versions() {
    use sage_domain::harness::HarnessCharacterisation::{
        Characterised, NewerThanTested, Uncharacterised,
    };
    let dir = temp_root().join(format!(
        "sage-antigravity-characterise-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let binary_name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let binary = dir.join(binary_name);
    write_test_executable(&binary, b"synthetic-agy-characterisation");

    let registry = Arc::new(crate::service::registry::BindingRegistry::new(
        sage_binding_codex::CodexBindingRegistration::unavailable_for_test(),
    ));
    for (version, expected) in [
        ("1.5.18", Uncharacterised),
        (ANTIGRAVITY_TESTED_VERSION, Characterised),
        ("1.5.20", NewerThanTested),
    ] {
        registry
            .antigravity_admission()
            .apply_discovery(Some(&InstalledHarness {
                id: "antigravity",
                executable: binary.clone(),
                version: Some(version.into()),
            }));
        let bound = registry
            .route(ANTIGRAVITY_BINDING_ID)
            .expect("route")
            .bound_build()
            .expect("bound build");
        assert_eq!(bound.reported_version, version);
        assert_eq!(bound.characterisation, expected, "{version}");
    }

    std::fs::remove_dir_all(dir).expect("cleanup");
}

fn curated_registry_snapshot(root: &Path, version: &str) -> CapabilitySnapshotV1 {
    let shim = root.join("npm").join("opencode.cmd");
    let registry = crate::service::registry::BindingRegistry::new_with_opencode_for_test(
        sage_binding_codex::CodexBindingRegistration::unavailable_for_test(),
        OpenCodeBindingRegistration::admitted_for_test(&shim, version),
    );
    let admitted = registry.resolve("opencode-acp").expect("resolve OpenCode");
    let snapshot = admitted
        .supported_capabilities()
        .expect("curated OpenCode snapshot");
    drop(admitted);
    snapshot
}

#[test]
fn the_negotiated_opencode_surface_matches_the_curated_registry_snapshot() {
    let characterised = scratch_dir("sage-opencode-agree");
    let observed = ready_runtime(
        &characterised,
        7,
        "opencode-agree",
        OPENCODE_OBSERVED_VERSION,
    );

    assert_eq!(
        observed.capabilities().expect("negotiated snapshot"),
        curated_registry_snapshot(&characterised, OPENCODE_OBSERVED_VERSION)
    );

    let uncharacterised = scratch_dir("sage-opencode-agree-next");
    let next = ready_runtime(&uncharacterised, 8, "opencode-agree-next", "1.18.22");

    assert_eq!(
        next.capabilities().expect("negotiated snapshot"),
        curated_registry_snapshot(&uncharacterised, "1.18.22")
    );
}

#[test]
fn advertised_access_policies_drive_permission_wire_outcomes() {
    use sage_acp_protocol::access_mode::SessionAccessMode;
    let root = scratch_dir("sage-opencode-admitted-policy");
    let target = root.join("file.txt");
    std::fs::write(&target, "before").unwrap();
    for capability in crate::service::registry::access::access_modes(
        "opencode-acp",
        OPENCODE_OBSERVED_VERSION,
        true,
    ) {
        let batch = workspace_permission_case(
            &root,
            &capability.label,
            "edit",
            target.to_str(),
            capability.id,
        );
        match capability.id {
            SessionAccessMode::ReadOnly => assert_eq!(
                egress_value(&batch.egress()[0])["result"]["outcome"]["outcome"],
                "cancelled"
            ),
            SessionAccessMode::Ask => {
                assert!(batch.egress().is_empty());
                assert!(
                    batch
                        .events()
                        .iter()
                        .any(|event| matches!(event, AdapterEvent::PermissionRequest { .. }))
                );
            }
            SessionAccessMode::WorkspaceWrite => assert_eq!(
                egress_value(&batch.egress()[0])["result"]["outcome"]["optionId"],
                "once"
            ),
            mode @ (SessionAccessMode::AcceptEdits
            | SessionAccessMode::Plan
            | SessionAccessMode::Auto
            | SessionAccessMode::FullAccess) => {
                panic!("OpenCode must not offer {mode:?}")
            }
        }
    }
}
