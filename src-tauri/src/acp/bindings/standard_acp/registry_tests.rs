use std::sync::Arc;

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

fn temp_root() -> std::path::PathBuf {
    sage_test_support::test_paths::temp_dir()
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

    let registry = Arc::new(crate::acp::service::registry::BindingRegistry::new(
        crate::acp::bindings::codex::CodexBindingRegistration::unavailable_for_test(),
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

fn curated_registry_snapshot(root: &TempRoot, version: &str) -> CapabilitySnapshotV1 {
    let shim = root.0.join("npm").join("opencode.cmd");
    let registry = crate::acp::service::registry::BindingRegistry::new_with_opencode_for_test(
        crate::acp::bindings::codex::CodexBindingRegistration::unavailable_for_test(),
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
    let characterised =
        TempRoot(temp_root().join(format!("sage-opencode-agree-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&characterised.0).expect("create root");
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

    let uncharacterised =
        TempRoot(temp_root().join(format!("sage-opencode-agree-next-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&uncharacterised.0).expect("create root");
    let next = ready_runtime(&uncharacterised, 8, "opencode-agree-next", "1.18.22");

    assert_eq!(
        next.capabilities().expect("negotiated snapshot"),
        curated_registry_snapshot(&uncharacterised, "1.18.22")
    );
}

#[test]
fn advertised_access_policies_drive_permission_wire_outcomes() {
    use sage_acp_protocol::access_mode::SessionAccessMode;
    let root = TempRoot(temp_root().join(format!(
        "sage-opencode-admitted-policy-{}",
        uuid::Uuid::new_v4()
    )));
    std::fs::create_dir_all(&root.0).unwrap();
    let target = root.0.join("file.txt");
    std::fs::write(&target, "before").unwrap();
    for capability in crate::acp::service::registry::access::access_modes(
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
