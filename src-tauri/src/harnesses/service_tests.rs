use crate::acp::{bindings::codex::CodexProjectRootAuthority, service::AcpService};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
};
use sage_project::ProjectRootAuthority;

#[cfg(windows)]
#[test]
fn codex_drift_transition_invalidates_the_shared_service_and_catalog_registration() {
    let registration = crate::acp::bindings::codex::CodexBindingRegistration::admitted_for_test();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    let service = AcpService::new_with_codex_for_test(database, registration.clone()).unwrap();
    let catalog = crate::harnesses::HarnessCatalog::with_codex_registration_and_presence(
        registration.clone(),
        crate::acp::bindings::codex::CodexHostPresence::Absent,
    )
    .settled_for_test();
    let project_root = CodexProjectRootAuthority::for_test(
        ProjectRootAuthority::for_test(
            SageProjectId::parse("project-drift").unwrap(),
            ProjectGeneration::ZERO,
            SageRootId::parse("root-drift").unwrap(),
            &std::env::current_dir().unwrap(),
        )
        .unwrap(),
    );

    assert!(registration.same_authority(&service.codex_registration()));
    assert_eq!(catalog.definitions().remove(0).install_state, "available");

    registration.induce_drift_for_test();
    assert_eq!(
        catalog.refresh_codex_registration(),
        Err(crate::acp::bindings::codex::CodexAdmissionUnavailable::Drift)
    );
    assert_eq!(
        catalog.definitions().remove(0).install_state,
        "notInstalled"
    );
    assert!(catalog.models("codex").unwrap().is_empty());

    assert!(
        service
            .codex_runtime(
                project_root,
                RuntimeEpoch::new(1).unwrap(),
                SageAgentSessionId::parse("session-drifted-registration").unwrap(),
            )
            .is_err()
    );
}
