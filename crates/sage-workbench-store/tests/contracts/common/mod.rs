use std::time::Duration;

use sage_acp_store::open_migrated_database;
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_domain::{
    chat::{ChatLifecycleRequest, ProjectLayoutRequest},
    harness::HarnessDefinition,
    project::BootstrapSnapshot,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    ChatArchiveStore, ChatCreateStore, HarnessCatalogRestore, ProjectCreateStore, WorkbenchStore,
};

struct NoCatalog;

impl HarnessCatalogRestore for NoCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        Vec::new()
    }
    fn restore_binding(&self, binding_id: &str, _: &mut Vec<HarnessDefinition>) -> String {
        binding_id.to_owned()
    }
    fn harness_serving_binding(&self, _: &str) -> Option<String> {
        None
    }
    fn preferred_available_harness_id(&self, _: &[HarnessDefinition]) -> Option<String> {
        None
    }
}

pub(crate) struct TestStore {
    pub(crate) db: Database,
    pub(crate) project: String,
    _dir: TestTempDir,
}

impl TestStore {
    pub(crate) fn new() -> Self {
        let dir = TestTempDir::new("sage-store-contract");
        let options = DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        };
        let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
        let project = db.create_project_from_root(&dir).unwrap().id;
        Self {
            db,
            project,
            _dir: dir,
        }
    }

    pub(crate) fn snapshot(&self) -> BootstrapSnapshot {
        self.db.bootstrap_snapshot_with_catalog(&NoCatalog).unwrap()
    }

    pub(crate) fn layout(&self, project_id: &str) -> ProjectLayoutRequest {
        let snapshot = self.snapshot();
        ProjectLayoutRequest {
            project_id: project_id.to_owned(),
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_root_id: snapshot.selected_root_id,
            selected_resource: snapshot.selected_resource,
        }
    }

    pub(crate) fn add_chat(&self, project_id: &str) -> String {
        self.db
            .create_chat_with_parent(project_id, &self.layout(project_id), None)
            .unwrap()
    }

    pub(crate) fn archive(&self, chat_id: &str) {
        self.db
            .archive_chat(&ChatLifecycleRequest {
                project_id: self.project.clone(),
                chat_id: chat_id.into(),
                current_layout: self.layout(&self.project),
            })
            .unwrap();
    }
}
