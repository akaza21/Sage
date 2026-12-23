#![cfg(windows)]

use sage_acp_protocol::{
    contract::{ClientIntentId, ProjectGeneration, SageChatId, SageProjectId, SageRootId},
    intent::BindingId,
};
use sage_acp_service::{
    AcpService, BindingProjectRoot, CodexDiscoveryWindow, GetCodexDiscoveryRequest,
    test_support::{ChatCreateStore, ProjectCreateStore, block_on, open_database},
};
use sage_acp_store::StartSessionCommand;
use sage_binding_codex::{CODEX_BINDING_ID, CodexBindingRegistration, CodexProjectRootAuthority};
use sage_domain::chat::ProjectLayoutRequest;
use sage_project::ProjectRootAuthority;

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

#[test]
fn a_helper_agents_question_reaches_the_chat_that_started_it() {
    use serde_json::json;
    let mut router = sage_acp_runtime::shared_host::HostRouter::new(sage_binding_codex::CodexScope);
    let chat = router.admit().unwrap();
    router.bind_thread(chat, "parent").unwrap();
    let ask = |helper: usize| {
        json!({"id": helper, "method": "item/commandExecution/requestApproval",
            "params": {"threadId": format!("helper-{helper}"), "turnId": "t", "itemId": "i"}})
    };
    for helper in 0..20 {
        let spawned = json!({"method": "item/completed", "params": {"threadId": "parent", "turnId": "t",
            "item": {"type": "collabAgentToolCall", "id": "s", "tool": "spawnAgent",
                "receiverThreadIds": [format!("helper-{helper}")]}}});
        assert_eq!(router.inbound(spawned).unwrap().fault, None);
    }
    assert_eq!(router.inbound(ask(0)).unwrap().deliveries, [(chat, ask(0))]);
    let refused = router.inbound(ask(19)).unwrap();
    assert!(refused.deliveries.is_empty() && refused.replies.len() == 1);
}
