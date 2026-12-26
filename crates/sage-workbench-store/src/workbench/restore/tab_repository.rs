use rusqlite::params;
use sage_core::error::{AppResult, refuse};
use sage_db::query::Query;

use sage_domain::{repository::RepositoryRef, resource::ResourceRef};

use super::validate_resource_for_project;

pub(crate) fn validate_layout_tab_repository(
    connection: &rusqlite::Connection,
    project_id: &str,
    kind: &str,
    resource: Option<&ResourceRef>,
    repository: Option<&RepositoryRef>,
) -> AppResult<()> {
    validate_tab_repository(kind, resource, repository)?;
    if let Some(repository) = repository {
        if repository.relative_path.is_empty() {
            validate_root_membership(connection, project_id, &repository.root_id)?;
        } else {
            validate_resource_for_project(
                connection,
                project_id,
                &repository.root_id,
                &repository.relative_path,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn validate_tab_repository(
    kind: &str,
    resource: Option<&ResourceRef>,
    repository: Option<&RepositoryRef>,
) -> AppResult<()> {
    let Some(repository) = repository else {
        return Ok(());
    };
    if kind != "diff" {
        return refuse("only persisted Diff tabs may carry a repository");
    }
    let Some(resource) = resource else {
        return refuse("nested Diff tabs require a resource");
    };
    if resource.root_id != repository.root_id {
        return refuse("repository root does not match the Diff resource root");
    }
    Ok(())
}

pub(crate) fn validate_root_membership(
    connection: &rusqlite::Connection,
    project_id: &str,
    root_id: &str,
) -> AppResult<()> {
    let matches: bool = connection.value(
        "SELECT EXISTS(
           SELECT 1 FROM project_roots WHERE id = ?1 AND project_id = ?2
         )",
        params![root_id, project_id],
    )?;
    if !matches {
        return refuse("layout resource root does not belong to its project");
    }
    Ok(())
}
