use sage_acp_protocol::{
    contract::{ClientIntentId, ProjectGeneration, SageChatId, SageProjectId, SageRootId},
    intent::BindingId,
};
use sage_acp_store::StartSessionCommand;
use sage_binding_codex::{CODEX_BINDING_ID, CodexBindingRegistration, CodexProjectRootAuthority};
use sage_domain::chat::ProjectLayoutRequest;
use sage_project::ProjectRootAuthority;
use sage_workbench_store::ProjectRegistryStore;

use crate::ipc::GetCodexDiscoveryRequest;
use crate::service::{AcpService, CodexDiscoveryWindow, registry::BindingProjectRoot};
use crate::test_support::{ChatCreateStore, ProjectCreateStore, block_on, open_database};

#[test]
fn first_codex_message_starts_after_the_user_switches_projects() {
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-svc-codex-first-send");
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let workspace = workspace.canonicalize().unwrap();
    let database = open_database(std::path::Path::new(":memory:")).unwrap();
    let project = database.create_project_with_chat(&workspace).unwrap();
    let project_id = SageProjectId::parse(project.id.clone()).unwrap();
    let root_id = SageRootId::parse(project.roots[0].id.clone()).unwrap();
    let chat_id = SageChatId::parse(
        database
            .create_chat(&ProjectLayoutRequest {
                project_id: project.id,
                tabs: Vec::new(),
                active_tab_id: None,
                selected_root_id: None,
                selected_resource: None,
            })
            .unwrap(),
    )
    .unwrap();
    let generation = ProjectGeneration::new(1).unwrap();
    let binding_id = BindingId::new("bindingId", CODEX_BINDING_ID).unwrap();
    let service = AcpService::new_with_codex_for_test(
        database,
        CodexBindingRegistration::admitted_for_test(),
    )
    .unwrap();
    let project_root = || {
        CodexProjectRootAuthority::for_test(
            ProjectRootAuthority::for_test(
                project_id.clone(),
                generation,
                root_id.clone(),
                &workspace,
            )
            .unwrap(),
        )
    };
    service.seed_codex_discovery_for_test(&project_root(), None);
    let discovery = service.codex_discovery_manager();
    let prepared = discovery
        .prepare(
            GetCodexDiscoveryRequest {
                refresh: false,
                project_id: project_id.clone(),
                project_generation: generation,
                binding_id: binding_id.clone(),
            },
            project_root(),
            CodexDiscoveryWindow::new().unwrap(),
        )
        .unwrap();

    service
        .project_switched(&SageProjectId::parse("another-project").unwrap())
        .unwrap();

    discovery.discover(prepared).unwrap();
    let revision = service
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    block_on(service.start_session(
        service.resolve_session_binding(&binding_id).unwrap(),
        &BindingProjectRoot::Codex(project_root()),
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id,
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: binding_id.clone(),
            binding_digest: String::new(),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        },
    ))
    .unwrap();
}
