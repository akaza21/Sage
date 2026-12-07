use crate::harnesses::HarnessCatalog;
use sage_domain::harness::HarnessDefinition;
use sage_workbench_store::workbench::persistence::store::HarnessCatalogRestore;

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

#[cfg(test)]
pub(crate) trait WorkbenchStore {
    fn bootstrap_snapshot(
        &self,
    ) -> sage_core::error::AppResult<sage_domain::project::BootstrapSnapshot>;

    fn bootstrap_snapshot_with_catalog(
        &self,
        harnesses: &HarnessCatalog,
    ) -> sage_core::error::AppResult<sage_domain::project::BootstrapSnapshot>;

    fn persist_project_layout(
        &self,
        request: &sage_domain::chat::ProjectLayoutRequest,
    ) -> sage_core::error::AppResult<()>;

    fn switch_project(
        &self,
        request: &sage_domain::project::ProjectSwitchRequest,
    ) -> sage_core::error::AppResult<()>;
}

#[cfg(test)]
impl WorkbenchStore for sage_db::database::Database {
    fn bootstrap_snapshot(
        &self,
    ) -> sage_core::error::AppResult<sage_domain::project::BootstrapSnapshot> {
        sage_workbench_store::workbench::persistence::store::WorkbenchStore::bootstrap_snapshot_with_catalog(
            self,
            &HarnessCatalog::default(),
        )
    }

    fn bootstrap_snapshot_with_catalog(
        &self,
        harnesses: &HarnessCatalog,
    ) -> sage_core::error::AppResult<sage_domain::project::BootstrapSnapshot> {
        sage_workbench_store::workbench::persistence::store::WorkbenchStore::bootstrap_snapshot_with_catalog(
            self,
            harnesses,
        )
    }

    fn persist_project_layout(
        &self,
        request: &sage_domain::chat::ProjectLayoutRequest,
    ) -> sage_core::error::AppResult<()> {
        sage_workbench_store::workbench::persistence::store::WorkbenchStore::persist_project_layout(
            self, request,
        )
    }

    fn switch_project(
        &self,
        request: &sage_domain::project::ProjectSwitchRequest,
    ) -> sage_core::error::AppResult<()> {
        sage_workbench_store::workbench::persistence::store::WorkbenchStore::switch_project(
            self, request,
        )
    }
}
