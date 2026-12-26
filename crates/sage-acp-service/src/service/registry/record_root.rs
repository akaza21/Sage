use crate::service::project_roots::ProjectRoots;
use sage_acp_core::ConfiguredResourceRoot;
use sage_binding_codex::CodexProjectRootAuthority;
use sage_core::error::AppError;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

#[derive(Debug, Clone, Copy)]
pub(super) enum RootPolicy {
    Codex,
    Claude,
    StandardAcp,
    Pi,
}

impl RootPolicy {
    pub(super) const fn requires_project_root(self) -> bool {
        matches!(self, Self::Codex)
    }
}

use sage_acp_core::MAX_ADDITIONAL_DIRS;

pub struct StandardAcpProjectRoots {
    pub primary: ProjectRootAuthority,
    pub additional: Vec<ProjectRootAuthority>,
}

pub enum BindingProjectRoot {
    Codex(CodexProjectRootAuthority),
    Claude(ProjectRootAuthority),
    StandardAcp(StandardAcpProjectRoots),
    Pi(ProjectRootAuthority),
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

pub(super) fn single_root_authority(
    database: &sage_db::database::Database,
    context: &dyn ProjectRoots,
) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
    only_root(
        database,
        context,
        AppError::InvalidRequest("the project requires exactly one root".into()),
        "project root identity is invalid",
    )
}

fn only_root(
    database: &sage_db::database::Database,
    context: &dyn ProjectRoots,
    not_one: AppError,
    bad_identity: &str,
) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
    let roots = database.root_records(context.project_id().as_str())?;
    let [root] = roots.as_slice() else {
        return Err(not_one.into());
    };
    let root_id = sage_acp_protocol::contract::SageRootId::parse(root.id.clone())
        .map_err(|_| AppError::InvalidRequest(bad_identity.into()))?;
    context.root_authority(database, &root_id)
}

pub(super) fn multi_root_authorities(
    database: &sage_db::database::Database,
    context: &dyn ProjectRoots,
) -> Result<StandardAcpProjectRoots, ProjectRootAcquisitionError> {
    let roots = database.root_records(context.project_id().as_str())?;
    if roots.is_empty() || roots.len() > 1 + MAX_ADDITIONAL_DIRS {
        return Err(
            AppError::InvalidRequest("the project must have between 1 and 9 roots".into()).into(),
        );
    }
    let mut authorities = Vec::with_capacity(roots.len());
    for root in roots {
        let root_id = sage_acp_protocol::contract::SageRootId::parse(root.id)
            .map_err(|_| AppError::InvalidRequest("project root identity is invalid".into()))?;
        authorities.push(context.root_authority(database, &root_id)?);
    }
    let mut iter = authorities.into_iter();
    let primary = iter
        .next()
        .ok_or_else(|| AppError::InvalidRequest("the project requires at least one root".into()))?;
    Ok(StandardAcpProjectRoots {
        primary,
        additional: iter.collect(),
    })
}

impl BindingProjectRoot {
    fn roots(&self) -> impl Iterator<Item = &ProjectRootAuthority> {
        let (primary, additional) = match self {
            Self::Codex(root) => (root.authority(), [].as_slice()),
            Self::Claude(root) | Self::Pi(root) => (root, [].as_slice()),
            Self::StandardAcp(roots) => (&roots.primary, roots.additional.as_slice()),
        };
        std::iter::once(primary).chain(additional)
    }

    pub(crate) fn project_matches(
        &self,
        project_id: &sage_acp_protocol::contract::SageProjectId,
    ) -> bool {
        self.roots().all(|root| root.scope().0 == project_id)
    }

    pub fn revalidate(&self) -> Result<(), BindingProjectRootError> {
        self.roots()
            .try_for_each(ProjectRootAuthority::revalidate)
            .map_err(|_| BindingProjectRootError::Revalidation)
    }

    pub fn native_root(&self) -> Result<String, BindingProjectRootError> {
        let root = self.roots().next().ok_or(BindingProjectRootError::Empty)?;
        let path = sage_core::win32_path::simplified(root.as_path());
        let path = path.to_str().ok_or(BindingProjectRootError::NonUnicode)?;
        (!path.is_empty())
            .then(|| path.to_owned())
            .ok_or(BindingProjectRootError::Empty)
    }

    pub fn codex_project_root(
        &self,
    ) -> Result<&CodexProjectRootAuthority, crate::service::CodexAdmissionRefusal> {
        match self {
            Self::Codex(root) => Ok(root),
            Self::Claude(_) | Self::StandardAcp(_) | Self::Pi(_) => {
                Err(sage_binding_codex::CodexAdmissionUnavailable::Drift.into())
            }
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

pub(super) fn codex_root_authority(
    database: &sage_db::database::Database,
    context: &dyn ProjectRoots,
) -> Result<CodexProjectRootAuthority, ProjectRootAcquisitionError> {
    only_root(
        database,
        context,
        AppError::HarnessUnavailable("Codex beta requires a Project with exactly one root".into()),
        "Codex project root identity is invalid",
    )
    .map(CodexProjectRootAuthority::new)
}
