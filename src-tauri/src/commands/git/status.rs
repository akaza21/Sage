use tauri::State;

use crate::state::AppState;
use sage_domain::{editor::FileDiff, repository::ProjectRepositoryStatus, resource::ResourceRef};
use sage_workbench_store::project_registry::ProjectRegistryStore;
use sage_workspace::Workspace;

#[tauri::command]
pub(crate) async fn get_repository_status(
    state: State<'_, AppState>,
) -> Result<ProjectRepositoryStatus, String> {
    let project_id = state
        .database
        .active_project_id()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no project is active".to_owned())?;
    let roots = state
        .database
        .root_records(&project_id)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|root| {
            let workspace =
                Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path)
                    .map_err(|error| error.to_string());
            (root.id, workspace)
        })
        .collect();
    Ok(sage_git::project_status(roots).await)
}

#[tauri::command]
pub(crate) async fn get_file_diff(
    state: State<'_, AppState>,
    resource: ResourceRef,
    scope: Option<sage_git::diff::GitDiffScope>,
) -> Result<FileDiff, String> {
    let workspace = state
        .database
        .resolve_active_resource(&resource)
        .map_err(|error| error.to_string())?;
    match scope {
        Some(scope) => sage_git::diff::scoped_file_diff(&workspace, &resource, Some(scope)).await,
        None => sage_git::diff::file_diff(&workspace, &resource).await,
    }
    .map_err(|error| error.to_string())
}
