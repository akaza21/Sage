#[cfg(test)]
use sage_harness_catalog::HarnessCatalog;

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
        sage_workbench_store::WorkbenchStore::bootstrap_snapshot_with_catalog(
            self,
            &HarnessCatalog::default(),
        )
    }

    fn bootstrap_snapshot_with_catalog(
        &self,
        harnesses: &HarnessCatalog,
    ) -> sage_core::error::AppResult<sage_domain::project::BootstrapSnapshot> {
        sage_workbench_store::WorkbenchStore::bootstrap_snapshot_with_catalog(self, harnesses)
    }

    fn persist_project_layout(
        &self,
        request: &sage_domain::chat::ProjectLayoutRequest,
    ) -> sage_core::error::AppResult<()> {
        sage_workbench_store::WorkbenchStore::persist_project_layout(self, request)
    }

    fn switch_project(
        &self,
        request: &sage_domain::project::ProjectSwitchRequest,
    ) -> sage_core::error::AppResult<()> {
        sage_workbench_store::WorkbenchStore::switch_project(self, request)
    }
}
