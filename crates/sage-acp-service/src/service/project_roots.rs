use sage_acp_protocol::contract::{SageProjectId, SageRootId};
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};

pub trait ProjectRoots {
    fn project_id(&self) -> &SageProjectId;
    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError>;
}
