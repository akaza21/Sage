//! Builds the shared `sage-repo-state` service over the project registry and
//! `settings.db`, and bridges its change notices into `BackendEvent`s. Every
//! Git and pull-request read in the UI goes through this one service.

use std::sync::Arc;

use sage_db::database::Database;
use sage_repo_state::{
    GhConfig, RefreshReason, RepoStateConfig, RepoStateEvent, RepoStateService, RootSpec,
};
use sage_workbench_store::{ProjectRegistryStore, SettingsStore};
use tokio::sync::broadcast;

use super::{BackendEvent, BackendRuntime};

pub(super) fn build(
    database: &Database,
    settings: &SettingsStore,
    tokio: &tokio::runtime::Handle,
    events: &broadcast::Sender<BackendEvent>,
) -> RepoStateService {
    let database = database.clone();
    let events = events.clone();
    RepoStateService::new(RepoStateConfig {
        runtime: tokio.clone(),
        roots: Arc::new(move |project_id: &str| {
            Ok(database
                .root_records(project_id)?
                .into_iter()
                .map(|root| RootSpec {
                    root_id: root.id,
                    path: root.absolute_path,
                })
                .collect())
        }),
        settings: Some(settings.clone()),
        gh: GhConfig::default(),
        events: Arc::new(move |event| {
            let project_id = match event {
                RepoStateEvent::GitChanged { project_id, .. }
                | RepoStateEvent::FilesChanged { project_id } => Some(project_id),
                RepoStateEvent::PullRequestsChanged => None,
            };
            let _ = events.send(BackendEvent::RepoStateChanged { project_id });
        }),
    })
}

impl BackendRuntime {
    pub fn repo_state(&self) -> &RepoStateService {
        &self.inner.repo_state
    }

    /// Sage changed the worktree itself (a save or an Explorer edit): one coalesced refresh.
    pub(super) fn after_workspace_edit<T>(&self, project_id: &str, result: T) -> T {
        self.inner
            .repo_state
            .refresh(project_id, RefreshReason::WorkspaceEdit);
        result
    }

    /// A Git mutation finished, successfully or not: the snapshot is re-read once.
    pub(super) fn after_git_mutation<T>(&self, project_id: &str, result: T) -> T {
        self.inner
            .repo_state
            .refresh(project_id, RefreshReason::GitMutation);
        result
    }
}
