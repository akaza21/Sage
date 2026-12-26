use sage_acp_core::{ConfiguredResourceRoot, MAX_ADDITIONAL_DIRS};
use sage_acp_protocol::contract::{SageProjectId, SageRootId};
use sage_core::error::AppError;
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

use crate::service::project_roots::ProjectRoots;

const BAD_IDENTITY: &str = "project root identity is invalid";

pub struct BindingProjectRoot {
    pub primary: ProjectRootAuthority,
    pub additional: Vec<ProjectRootAuthority>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BindingProjectRootError {
    #[error("the admitted project root no longer revalidates")]
    Revalidation,
    #[error("the admitted project root is not valid UTF-8")]
    NonUnicode,
    #[error("the admitted project root is empty")]
    Empty,
}

type Acquired = Result<BindingProjectRoot, ProjectRootAcquisitionError>;

pub(super) fn single(database: &Database, context: &dyn ProjectRoots) -> Acquired {
    let not_one = AppError::InvalidRequest("the project requires exactly one root".into());
    acquire(database, context, 1, not_one, BAD_IDENTITY)
}

pub(super) fn codex(database: &Database, context: &dyn ProjectRoots) -> Acquired {
    let not_one =
        AppError::HarnessUnavailable("Codex beta requires a Project with exactly one root".into());
    let bad_identity = "Codex project root identity is invalid";
    acquire(database, context, 1, not_one, bad_identity)
}

pub(super) fn several(database: &Database, context: &dyn ProjectRoots) -> Acquired {
    let refused = AppError::InvalidRequest("the project must have between 1 and 9 roots".into());
    acquire(
        database,
        context,
        1 + MAX_ADDITIONAL_DIRS,
        refused,
        BAD_IDENTITY,
    )
}

fn acquire(
    database: &Database,
    context: &dyn ProjectRoots,
    most: usize,
    wrong_count: AppError,
    bad_identity: &str,
) -> Acquired {
    let roots = database.root_records(context.project_id().as_str())?;
    if roots.len() > most {
        return Err(wrong_count.into());
    }
    let mut authorities = roots.into_iter().map(|root| {
        let root_id = SageRootId::parse(root.id)
            .map_err(|_| AppError::InvalidRequest(bad_identity.into()))?;
        context.root_authority(database, &root_id)
    });
    let Some(primary) = authorities.next() else {
        return Err(wrong_count.into());
    };
    Ok(BindingProjectRoot {
        primary: primary?,
        additional: authorities.collect::<Result<_, _>>()?,
    })
}

impl BindingProjectRoot {
    fn roots(&self) -> impl Iterator<Item = &ProjectRootAuthority> {
        std::iter::once(&self.primary).chain(&self.additional)
    }

    pub(crate) fn project_matches(&self, project_id: &SageProjectId) -> bool {
        self.roots().all(|root| root.scope().0 == project_id)
    }

    pub fn revalidate(&self) -> Result<(), BindingProjectRootError> {
        self.roots()
            .try_for_each(ProjectRootAuthority::revalidate)
            .map_err(|_| BindingProjectRootError::Revalidation)
    }

    pub fn native_root(&self) -> Result<String, BindingProjectRootError> {
        let path = sage_core::win32_path::simplified(self.primary.as_path());
        match path.to_str() {
            None => Err(BindingProjectRootError::NonUnicode),
            Some("") => Err(BindingProjectRootError::Empty),
            Some(path) => Ok(path.to_owned()),
        }
    }

    pub(crate) fn configured_resource_roots(&self) -> Vec<ConfiguredResourceRoot> {
        self.roots()
            .map(|root| ConfiguredResourceRoot {
                root_id: root.scope().2.clone(),
                canonical_native_root: root.as_path().to_owned(),
            })
            .collect()
    }
}
