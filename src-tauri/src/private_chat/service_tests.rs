use crate::project_registry::ProjectRootAuthorityStore;
use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_protocol::{
    contract::{ClientIntentId, ProjectGeneration, RuntimeEpoch, SageChatId, SageProjectId},
    intent::BindingId,
};
use sage_acp_runtime::ActivationMode;
use sage_acp_service::service::registry::{BindingProjectRoot, BindingRegistry};
use sage_acp_service::service::*;
use sage_acp_store::store::{ActivateSessionCommand, StartSessionCommand};
use sage_binding_codex::CodexBindingRegistration;
use sage_workbench_store::project_registry::{ProjectRegistryStore, create::ProjectCreateStore};
use std::{fs, sync::Arc};

#[cfg(all(windows, feature = "acp-fixture"))]
#[path = "service_tests/live.rs"]
mod live;

#[test]
fn private_chat_session_uses_its_registered_folder_and_freezes_scope_before_a_turn() {
    tauri::async_runtime::block_on(async {
        let root = std::env::current_dir()
            .unwrap()
            .join("work")
            .join(format!("private-session-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let launcher = root.join("claude.exe");
        fs::write(&launcher, b"claude").unwrap();
        let database = crate::database::open_database(&root.join("sage.db")).unwrap();
        let real = database.create_project_with_chat(&root).unwrap();
        let chat = uuid::Uuid::new_v4().to_string();
        sage_workbench_store::private_chat::create(&database, None, &chat).unwrap();
        let snapshot = database.bootstrap_snapshot().unwrap();
        let project = snapshot.project.unwrap();
        let folder = database.root_records(&project.id).unwrap()[0]
            .absolute_path
            .clone();
        assert!(!folder.to_string_lossy().starts_with(r"\\?\"));
        let project_id = SageProjectId::parse(project.id.clone()).unwrap();
        let chat_id = SageChatId::parse(chat.clone()).unwrap();
        let state = crate::state::AppState::new(database.clone());
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();
        let authority = database.selected_project_root_authority(&context).unwrap();
        let registry = BindingRegistry::new(CodexBindingRegistration::unavailable_for_test());
        registry.claude_sdk_admission().apply_discovery(Some(
            &sage_acp_core::harness_discovery::InstalledHarness {
                id: "claude-code",
                executable: launcher,
                version: Some("2.1.300".into()),
            },
        ));
        let service =
            AcpService::new_with_registry_for_test(database.clone(), Arc::new(registry)).unwrap();
        let revision = service
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .unwrap()
            .projection_revision;
        let started = service
            .start_session(
                service
                    .binding_registry()
                    .resolve("claude-code-sdk")
                    .unwrap(),
                &BindingProjectRoot::Claude(authority),
                StartSessionCommand {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    expected_projection_revision: revision,
                    client_intent_id: ClientIntentId::new(),
                    binding_id: BindingId::new("bindingId", "claude-code-sdk").unwrap(),
                    binding_digest: "test".into(),
                    harness_version: None,
                    model_id: None,
                    now_millis: sage_core::time::now_millis(),
                },
            )
            .await
            .unwrap();
        let authority = database.selected_project_root_authority(&context).unwrap();
        let prepared = service
            .prepare_session_activation_for_test(
                service
                    .binding_registry()
                    .resolve("claude-code-sdk")
                    .unwrap(),
                ActivateSessionCommand {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    expected_projection_revision: started.projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    session_id: started.session_id,
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    artifact_digest: "test".into(),
                    now_millis: sage_core::time::now_millis(),
                },
                BindingProjectRoot::Claude(authority),
            )
            .unwrap();
        let ActivationMode::New { native_root, .. } = prepared.mode() else {
            panic!("expected a new session");
        };
        assert!(!native_root.starts_with(r"\\?\"));
        assert_eq!(
            sage_project::authority_path_key(
                &std::path::Path::new(native_root).canonicalize().unwrap(),
            ),
            sage_project::authority_path_key(&folder.canonicalize().unwrap()),
        );
        assert!(
            service
                .load_chat_page(project_id, chat_id, None)
                .unwrap()
                .turns
                .as_slice()
                .is_empty()
        );
        drop(context);
        let current = sage_domain::chat::ProjectLayoutRequest {
            project_id: project.id,
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_root_id: snapshot.selected_root_id,
            selected_resource: snapshot.selected_resource,
        };
        assert!(
            sage_workbench_store::private_chat::set_project(
                &database,
                &current,
                &chat,
                Some(&real.id)
            )
            .is_err()
        );
        drop(prepared);
        service.shutdown_blocking().unwrap();
        drop(service);
        drop(state);
        drop(database);
        fs::remove_dir_all(root).unwrap();
    });
}
