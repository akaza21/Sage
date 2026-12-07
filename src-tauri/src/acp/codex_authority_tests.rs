use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_core::error::AppError;

use crate::state::AppState;
use sage_acp_service::service::registry::CodexRootAuthorityStore;
use sage_workbench_store::project_registry::{ProjectRegistryStore, create::ProjectCreateStore};

#[test]
fn codex_authority_accepts_exactly_one_registered_root_without_process_admission() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let base =
            std::env::temp_dir().join(format!("sage-codex-one-root-{}", uuid::Uuid::new_v4()));
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();
        let before = sage_acp_core::process::TreeCapacityPool::global().usage();

        let authority = database.codex_project_root_authority(&context).unwrap();

        assert_eq!(authority.project_id(), &project_id);
        assert_eq!(authority.root_id().as_str(), project.roots[0].id);
        assert_eq!(
            sage_acp_core::process::TreeCapacityPool::global().usage(),
            before
        );
        drop(authority);
        drop(context);
        let _ = std::fs::remove_dir_all(base);
    });
}

#[test]
fn codex_authority_rejects_two_registered_roots_without_process_admission() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let base =
            std::env::temp_dir().join(format!("sage-codex-two-roots-{}", uuid::Uuid::new_v4()));
        let first = base.join("first");
        let second = base.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&first).unwrap();
        database.add_project_root(&project.id, &second).unwrap();
        let state = AppState::new(database.clone());
        let project_id = SageProjectId::parse(project.id).unwrap();
        let context = state
            .lock_active_project(&project_id, ProjectGeneration::ZERO)
            .await
            .unwrap();
        let before = sage_acp_core::process::TreeCapacityPool::global().usage();

        assert!(matches!(
            database.codex_project_root_authority(&context),
            Err(AppError::HarnessUnavailable(_))
        ));
        assert_eq!(
            sage_acp_core::process::TreeCapacityPool::global().usage(),
            before
        );
        drop(context);
        let _ = std::fs::remove_dir_all(base);
    });
}
