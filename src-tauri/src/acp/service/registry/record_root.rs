use super::RegistryAdmissionUnavailable;
use crate::acp::{
    bindings::codex::CodexProjectRootAuthority, resource_mapper::ConfiguredResourceRoot,
};
use crate::project_registry::ProjectRegistryStore;
use sage_core::error::AppError;
use sage_project::ProjectRootAcquisitionError;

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

use crate::acp::core::native_launch::MAX_ADDITIONAL_DIRS;

pub(crate) struct StandardAcpProjectRoots {
    pub(crate) primary: sage_project::ProjectRootAuthority,
    pub(crate) additional: Vec<sage_project::ProjectRootAuthority>,
}

impl StandardAcpProjectRoots {
    #[cfg(test)]
    pub(crate) fn single(primary: sage_project::ProjectRootAuthority) -> Self {
        Self {
            primary,
            additional: Vec::new(),
        }
    }
}

pub(crate) enum BindingProjectRoot {
    Codex(CodexProjectRootAuthority),
    Claude(sage_project::ProjectRootAuthority),
    StandardAcp(StandardAcpProjectRoots),
    Pi(sage_project::ProjectRootAuthority),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum BindingProjectRootError {
    #[error("the admitted project root no longer revalidates")]
    Revalidation,
    #[error("the admitted project root is not valid UTF-8")]
    NonUnicode,
    #[error("the admitted project root is empty")]
    Empty,
}

pub(super) fn single_root_authority(
    database: &sage_db::database::Database,
    context: &crate::state::ActiveProjectContext<'_>,
) -> Result<sage_project::ProjectRootAuthority, ProjectRootAcquisitionError> {
    let roots = database.root_records(context.project_id().as_str())?;
    let [root] = roots.as_slice() else {
        return Err(
            AppError::InvalidRequest("the project requires exactly one root".into()).into(),
        );
    };
    let root_id = sage_acp_protocol::contract::SageRootId::parse(root.id.clone())
        .map_err(|_| AppError::InvalidRequest("project root identity is invalid".into()))?;
    database.project_root_authority(context, &root_id)
}

pub(super) fn multi_root_authorities(
    database: &sage_db::database::Database,
    context: &crate::state::ActiveProjectContext<'_>,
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
        authorities.push(database.project_root_authority(context, &root_id)?);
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
    pub(crate) fn project_matches(
        &self,
        project_id: &sage_acp_protocol::contract::SageProjectId,
    ) -> bool {
        match self {
            Self::Codex(root) => root.project_id() == project_id,
            Self::Claude(root) => root.scope().0 == project_id,
            Self::StandardAcp(roots) => {
                roots.primary.scope().0 == project_id
                    && roots
                        .additional
                        .iter()
                        .all(|root| root.scope().0 == project_id)
            }
            Self::Pi(root) => root.scope().0 == project_id,
        }
    }

    pub(crate) fn revalidate(&self) -> Result<(), BindingProjectRootError> {
        match self {
            Self::Codex(root) => root
                .revalidate()
                .map_err(|_| BindingProjectRootError::Revalidation),
            Self::Claude(root) => root
                .revalidate()
                .map_err(|_| BindingProjectRootError::Revalidation),
            Self::StandardAcp(roots) => {
                roots
                    .primary
                    .revalidate()
                    .map_err(|_| BindingProjectRootError::Revalidation)?;
                for extra in &roots.additional {
                    extra
                        .revalidate()
                        .map_err(|_| BindingProjectRootError::Revalidation)?;
                }
                Ok(())
            }
            Self::Pi(root) => root
                .revalidate()
                .map_err(|_| BindingProjectRootError::Revalidation),
        }
    }

    pub(crate) fn native_root(&self) -> Result<String, BindingProjectRootError> {
        let path = match self {
            Self::Codex(root) => root.as_path(),
            Self::Claude(root) => root.as_path(),
            Self::StandardAcp(roots) => roots.primary.as_path(),
            Self::Pi(root) => root.as_path(),
        };
        let path = sage_core::win32_path::simplified(path);
        let path = path.to_str().ok_or(BindingProjectRootError::NonUnicode)?;
        (!path.is_empty())
            .then(|| path.to_owned())
            .ok_or(BindingProjectRootError::Empty)
    }

    pub(crate) fn codex_project_root(
        &self,
    ) -> Result<&CodexProjectRootAuthority, RegistryAdmissionUnavailable> {
        match self {
            Self::Codex(root) => Ok(root),
            Self::Claude(_) | Self::StandardAcp(_) => Err(RegistryAdmissionUnavailable::Drift),
            Self::Pi(_) => Err(RegistryAdmissionUnavailable::Drift),
        }
    }

    pub(crate) fn configured_resource_roots(&self) -> Vec<ConfiguredResourceRoot> {
        match self {
            Self::Codex(root) => vec![ConfiguredResourceRoot {
                root_id: root.root_id().clone(),
                canonical_native_root: root.as_path().to_owned(),
            }],
            Self::Claude(root) => vec![ConfiguredResourceRoot {
                root_id: root.scope().2.clone(),
                canonical_native_root: root.as_path().to_owned(),
            }],
            Self::StandardAcp(roots) => std::iter::once(&roots.primary)
                .chain(roots.additional.iter())
                .map(|root| ConfiguredResourceRoot {
                    root_id: root.scope().2.clone(),
                    canonical_native_root: root.as_path().to_owned(),
                })
                .collect(),
            Self::Pi(root) => vec![ConfiguredResourceRoot {
                root_id: root.scope().2.clone(),
                canonical_native_root: root.as_path().to_owned(),
            }],
        }
    }
}

pub(crate) trait CodexRootAuthorityStore {
    fn codex_project_root_authority(
        &self,
        context: &crate::state::ActiveProjectContext<'_>,
    ) -> sage_core::error::AppResult<CodexProjectRootAuthority>;
}

impl CodexRootAuthorityStore for sage_db::database::Database {
    fn codex_project_root_authority(
        &self,
        context: &crate::state::ActiveProjectContext<'_>,
    ) -> sage_core::error::AppResult<CodexProjectRootAuthority> {
        codex_root_authority(self, context).map_err(Into::into)
    }
}

pub(super) fn codex_root_authority(
    database: &sage_db::database::Database,
    context: &crate::state::ActiveProjectContext<'_>,
) -> Result<CodexProjectRootAuthority, ProjectRootAcquisitionError> {
    let roots = database.root_records(context.project_id().as_str())?;
    let [root] = roots.as_slice() else {
        return Err(AppError::HarnessUnavailable(
            "Codex beta requires a Project with exactly one root".into(),
        )
        .into());
    };
    let root_id = sage_acp_protocol::contract::SageRootId::parse(root.id.clone())
        .map_err(|_| AppError::InvalidRequest("Codex project root identity is invalid".into()))?;
    database
        .project_root_authority(context, &root_id)
        .map(CodexProjectRootAuthority::new)
}
