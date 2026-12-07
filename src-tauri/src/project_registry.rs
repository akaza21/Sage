use crate::state::ActiveProjectContext;
use sage_acp_protocol::contract::SageRootId;
use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};

pub(crate) use sage_workbench_store::project_registry::ProjectRegistryStore;

#[cfg(test)]
pub(crate) mod create {
    pub(crate) use sage_workbench_store::project_registry::create::ProjectCreateStore;
}

pub(crate) trait ProjectRootAuthorityStore {
    fn selected_project_root_authority(
        &self,
        context: &ActiveProjectContext<'_>,
    ) -> AppResult<ProjectRootAuthority>;

    fn project_root_authority(
        &self,
        context: &ActiveProjectContext<'_>,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError>;
}

impl ProjectRootAuthorityStore for Database {
    fn selected_project_root_authority(
        &self,
        context: &ActiveProjectContext<'_>,
    ) -> AppResult<ProjectRootAuthority> {
        self.selected_project_root_authority_for(context.project_id(), context.generation())
    }

    fn project_root_authority(
        &self,
        context: &ActiveProjectContext<'_>,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        self.project_root_authority_for(context.project_id(), context.generation(), root_id)
    }
}

impl sage_acp_service::service::project_roots::ProjectRoots for ActiveProjectContext<'_> {
    fn project_id(&self) -> &sage_acp_protocol::contract::SageProjectId {
        ActiveProjectContext::project_id(self)
    }

    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        database.project_root_authority(self, root_id)
    }
}

#[cfg(all(test, windows))]
mod authority_tests;
#[cfg(test)]
mod tests;
