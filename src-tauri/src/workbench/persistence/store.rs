use crate::harnesses::HarnessCatalog;
use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_domain::{
    chat::ProjectLayoutRequest,
    harness::HarnessDefinition,
    project::{BootstrapSnapshot, ProjectSwitchRequest},
};
use sage_workbench_store::workbench::persistence::store::{
    HarnessCatalogRestore, WorkbenchStore as StoreWorkbenchStore,
};

impl HarnessCatalogRestore for HarnessCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        HarnessCatalog::definitions(self)
    }

    fn restore_binding(
        &self,
        binding_id: &str,
        definitions: &mut Vec<HarnessDefinition>,
    ) -> String {
        HarnessCatalog::restore_binding(self, binding_id, definitions)
    }

    fn harness_serving_binding(&self, binding_id: &str) -> Option<String> {
        HarnessCatalog::harness_serving_binding(self, binding_id)
    }

    fn preferred_available_harness_id(&self, definitions: &[HarnessDefinition]) -> Option<String> {
        HarnessCatalog::preferred_available_harness_id(definitions)
    }
}

pub(crate) trait WorkbenchStore {
    #[cfg(test)]
    fn bootstrap_snapshot(&self) -> AppResult<BootstrapSnapshot>;

    fn bootstrap_snapshot_with_catalog(
        &self,
        harnesses: &HarnessCatalog,
    ) -> AppResult<BootstrapSnapshot>;

    fn persist_project_layout(&self, request: &ProjectLayoutRequest) -> AppResult<()>;

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()>;
}

impl WorkbenchStore for Database {
    #[cfg(test)]
    fn bootstrap_snapshot(&self) -> AppResult<BootstrapSnapshot> {
        StoreWorkbenchStore::bootstrap_snapshot_with_catalog(self, &HarnessCatalog::default())
    }

    fn bootstrap_snapshot_with_catalog(
        &self,
        harnesses: &HarnessCatalog,
    ) -> AppResult<BootstrapSnapshot> {
        StoreWorkbenchStore::bootstrap_snapshot_with_catalog(self, harnesses)
    }

    fn persist_project_layout(&self, request: &ProjectLayoutRequest) -> AppResult<()> {
        StoreWorkbenchStore::persist_project_layout(self, request)
    }

    fn switch_project(&self, request: &ProjectSwitchRequest) -> AppResult<()> {
        StoreWorkbenchStore::switch_project(self, request)
    }
}
