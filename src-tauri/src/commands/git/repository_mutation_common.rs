use std::future::Future;

use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_domain::{
    file_operations::{
        GitFileMutationCommandError, GitFileMutationError, GitFileMutationErrorKind,
        GitProcessState, GitRepositoryCheckoutResult, GitRepositoryCommitResult,
    },
    repository::ProjectRepositoryStatus,
};
use sage_workspace::Workspace;
use tokio::sync::RwLockWriteGuard;

use crate::state::AppState;
use sage_workbench_store::project_registry::ProjectRegistryStore;

pub(crate) const MAX_GIT_PROJECT_ID_BYTES: usize = 512;
const MAX_GIT_ROOT_ID_BYTES: usize = 512;

pub(crate) struct GitCommandLabels<'a> {
    pub subject: &'a str,
    pub requested: &'a str,
    pub outcome: &'a str,
}

pub(crate) struct AdmittedGitRoot<'a> {
    pub transition_epoch: RwLockWriteGuard<'a, u64>,
    pub workspace: Workspace,
    pub repository_roots: Vec<(String, AppResult<Workspace>)>,
}

pub(crate) struct AdmittedRootOutcome {
    project_id: String,
    root_id: String,
    transition_epoch: u64,
    repositories: ProjectRepositoryStatus,
    error: Option<GitFileMutationError>,
}

impl From<AdmittedRootOutcome> for GitRepositoryCheckoutResult {
    fn from(outcome: AdmittedRootOutcome) -> Self {
        Self {
            project_id: outcome.project_id,
            root_id: outcome.root_id,
            transition_epoch: outcome.transition_epoch,
            repositories: outcome.repositories,
            error: outcome.error,
        }
    }
}

impl From<AdmittedRootOutcome> for GitRepositoryCommitResult {
    fn from(outcome: AdmittedRootOutcome) -> Self {
        Self {
            project_id: outcome.project_id,
            root_id: outcome.root_id,
            transition_epoch: outcome.transition_epoch,
            repositories: outcome.repositories,
            error: outcome.error,
        }
    }
}

pub(crate) fn check_root_identity(
    project_id: &str,
    root_id: &str,
    labels: &GitCommandLabels<'_>,
) -> AppResult<()> {
    let subject = labels.subject;
    if project_id.is_empty() || project_id.len() > MAX_GIT_PROJECT_ID_BYTES {
        return Err(AppError::InvalidRequest(format!(
            "{subject} Project identity exceeds its bounded contract"
        )));
    }
    if root_id.is_empty() || root_id.len() > MAX_GIT_ROOT_ID_BYTES {
        return Err(AppError::InvalidRequest(format!(
            "{subject} root identity exceeds its bounded contract"
        )));
    }
    Ok(())
}

pub(crate) async fn admit_project<'a>(
    state: &'a AppState,
    project_id: &str,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
) -> AppResult<RwLockWriteGuard<'a, u64>> {
    let transition_epoch = state.project_transitions.lock().await;
    if *transition_epoch != expected_transition_epoch {
        return Err(AppError::InvalidRequest(format!(
            "Project changed before the requested {}",
            labels.requested
        )));
    }
    let active_project_id = state
        .database
        .active_project_id()?
        .ok_or_else(|| AppError::InvalidRequest("no Project is active".into()))?;
    if active_project_id != project_id {
        return Err(AppError::InvalidRequest(format!(
            "{} does not belong to the active Project",
            labels.subject
        )));
    }
    Ok(transition_epoch)
}

pub(crate) async fn admit_root<'a>(
    state: &'a AppState,
    project_id: &str,
    root_id: &str,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
) -> AppResult<AdmittedGitRoot<'a>> {
    let transition_epoch =
        admit_project(state, project_id, expected_transition_epoch, labels).await?;
    let roots = state.database.root_records(project_id)?;
    let target = roots
        .iter()
        .find(|root| root.id == root_id)
        .ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "{} root does not belong to the active Project",
                labels.subject
            ))
        })?;
    let workspace =
        Workspace::open_registered_root(&target.project_id, &target.id, &target.absolute_path)?;
    let repository_roots = roots
        .iter()
        .map(|root| {
            let workspace = if root.id == target.id {
                Ok(workspace.clone())
            } else {
                Workspace::open_registered_root(&root.project_id, &root.id, &root.absolute_path)
            };
            (root.id.clone(), workspace)
        })
        .collect();
    Ok(AdmittedGitRoot {
        transition_epoch,
        workspace,
        repository_roots,
    })
}

pub(crate) async fn run_on_admitted_root<R, F, Fut>(
    state: &AppState,
    project_id: String,
    root_id: String,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
    operation: F,
) -> AppResult<R>
where
    R: From<AdmittedRootOutcome>,
    F: FnOnce(Workspace) -> Fut,
    Fut: Future<Output = AppResult<()>>,
{
    check_root_identity(&project_id, &root_id, labels)?;
    let AdmittedGitRoot {
        transition_epoch,
        workspace,
        repository_roots,
    } = admit_root(
        state,
        &project_id,
        &root_id,
        expected_transition_epoch,
        labels,
    )
    .await?;
    let error = effect_unknown_error(operation(workspace).await, labels)?;
    Ok(R::from(AdmittedRootOutcome {
        project_id,
        root_id,
        transition_epoch: *transition_epoch,
        repositories: sage_git::index_status::index_project_status(repository_roots).await,
        error,
    }))
}

pub(crate) fn effect_unknown_error(
    result: AppResult<()>,
    labels: &GitCommandLabels<'_>,
) -> AppResult<Option<GitFileMutationError>> {
    match result {
        Ok(()) => Ok(None),
        Err(AppError::GitEffectUnknown(_)) => Ok(Some(GitFileMutationError {
            kind: GitFileMutationErrorKind::EffectUnknown,
            message: format!(
                "The Git {} outcome is uncertain. Source Control recovery is incomplete; refresh to reconcile authoritative Git state.",
                labels.outcome
            ),
        })),
        Err(error) => Err(error),
    }
}

pub(crate) fn refreshed_effect_unknown_error(
    result: AppResult<()>,
) -> AppResult<Option<GitFileMutationError>> {
    match result {
        Ok(()) => Ok(None),
        Err(AppError::GitEffectUnknown(message)) => Ok(Some(GitFileMutationError {
            kind: GitFileMutationErrorKind::EffectUnknown,
            message: format!(
                "{message}. Source Control was refreshed to show authoritative Git state."
            ),
        })),
        Err(error) => Err(error),
    }
}

pub(crate) fn process_state(state: GitContainmentState) -> GitProcessState {
    match state {
        GitContainmentState::TerminatedUnreaped => GitProcessState::TerminatedUnreaped,
        GitContainmentState::PotentiallyRunning => GitProcessState::PotentiallyRunning,
    }
}

pub(crate) fn command_error(
    error: AppError,
    public: fn(&AppError) -> String,
) -> GitFileMutationCommandError {
    match error {
        AppError::GitContainment { state, .. } => GitFileMutationCommandError::Containment {
            process_state: process_state(state),
            message: sage_git::public_error::containment().into(),
        },
        error => GitFileMutationCommandError::Failed {
            message: public(&error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REBASE: GitCommandLabels<'static> = GitCommandLabels {
        subject: "Continue rebase",
        requested: "rebase continue",
        outcome: "rebase",
    };

    fn invalid(result: AppResult<()>) -> String {
        match result {
            Err(AppError::InvalidRequest(message)) => message,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn identity_bounds_keep_each_command_wording_and_exact_byte_limits() {
        let at_limit = "p".repeat(MAX_GIT_PROJECT_ID_BYTES);
        let over = "p".repeat(MAX_GIT_PROJECT_ID_BYTES + 1);
        assert!(check_root_identity(&at_limit, &at_limit, &REBASE).is_ok());
        assert_eq!(
            invalid(check_root_identity(&over, "root", &REBASE)),
            "Continue rebase Project identity exceeds its bounded contract"
        );
        assert_eq!(
            invalid(check_root_identity("project", "", &REBASE)),
            "Continue rebase root identity exceeds its bounded contract"
        );
    }

    #[test]
    fn only_an_uncertain_effect_becomes_a_typed_result_error() {
        assert!(effect_unknown_error(Ok(()), &REBASE).unwrap().is_none());
        let uncertain =
            effect_unknown_error(Err(AppError::GitEffectUnknown("raw".into())), &REBASE)
                .unwrap()
                .expect("typed error");
        assert_eq!(uncertain.kind, GitFileMutationErrorKind::EffectUnknown);
        assert_eq!(
            uncertain.message,
            "The Git rebase outcome is uncertain. Source Control recovery is incomplete; refresh to reconcile authoritative Git state."
        );
        assert!(effect_unknown_error(Err(AppError::Git("x".into())), &REBASE).is_err());
    }

    #[test]
    fn command_errors_hide_raw_git_output_and_type_containment() {
        let failed = command_error(
            AppError::Git(r"fatal: C:\private\repo".into()),
            sage_git::public_error::rebase,
        );
        let GitFileMutationCommandError::Failed { message } = failed else {
            panic!("expected Failed");
        };
        assert!(!message.contains("private"));
        let contained = command_error(
            AppError::GitContainment {
                state: GitContainmentState::PotentiallyRunning,
                message: "raw".into(),
            },
            sage_git::public_error::rebase,
        );
        assert!(matches!(
            contained,
            GitFileMutationCommandError::Containment {
                process_state: GitProcessState::PotentiallyRunning,
                ..
            }
        ));
    }
}
