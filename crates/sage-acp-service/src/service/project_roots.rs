use sage_acp_protocol::contract::{SageProjectId, SageRootId};
use sage_core::error::AppResult;
use sage_db::{Connection, database::Database};
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority, RootRecord};

pub trait ProjectRoots {
    fn project_id(&self) -> &SageProjectId;
    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError>;
}

pub fn active_project_id(connection: &Connection) -> AppResult<Option<String>> {
    sage_workbench_store::project_registry::active_project_id(connection)
}

pub fn root_records(connection: &Connection, project_id: &str) -> AppResult<Vec<RootRecord>> {
    sage_workbench_store::project_registry::root_records(connection, project_id)
}
