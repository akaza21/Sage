use std::future::Future;

use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_domain::{
    file_operations::{
        GitFileMutationCommandError, GitFileMutationError, GitFileMutationErrorKind,
        GitProcessState, GitRepositoryBranchRenameRequest, GitRepositoryCheckoutRequest,
        GitRepositoryCheckoutResult, GitRepositoryCherryPickContinueRequest,
        GitRepositoryCommitRequest, GitRepositoryCommitResult, GitRepositoryPullRequest,
        GitRepositoryRebaseContinueRequest, GitRepositoryRemoteTransportRequest,
        GitRepositoryRemoteTransportResult, GitRepositoryRevertContinueRequest,
        GitRepositorySequenceAbortRequest,
    },
    repository::ProjectRepositoryStatus,
};
use sage_workspace::Workspace;
use tokio::sync::RwLockWriteGuard;

use crate::state::AppState;
use sage_workbench_store::ProjectRegistryStore;

pub(crate) const MAX_GIT_PROJECT_ID_BYTES: usize = 512;
const MAX_GIT_ROOT_ID_BYTES: usize = 512;
const MAX_GIT_REMOTE_NAME_BYTES: usize = 255;

pub(crate) struct GitCommandLabels<'a> {
    pub subject: &'a str,
    pub requested: &'a str,
    pub outcome: &'a str,
}

impl<'a> GitCommandLabels<'a> {
    pub(crate) const fn same(name: &'a str, outcome: &'a str) -> Self {
        Self::new(name, name, outcome)
    }

    pub(crate) const fn new(subject: &'a str, requested: &'a str, outcome: &'a str) -> Self {
        Self {
            subject,
            requested,
            outcome,
        }
    }
}

pub(crate) trait AdmittedRootRequest {
    type Payload;

    fn into_root_parts(self) -> (String, String, Self::Payload);
}

macro_rules! impl_root_request {
    ($req:ty => $payload:ty, |$r:ident| $extract:expr) => {
        impl AdmittedRootRequest for $req {
            type Payload = $payload;
            fn into_root_parts(self) -> (String, String, Self::Payload) {
                let $r = self;
                ($r.project_id, $r.root_id, $extract)
            }
        }
    };
    ($($req:ty),+ $(,)?) => {
        $(impl_root_request!($req => (), |_r| ());)+
    };
}

impl_root_request!(GitRepositoryCheckoutRequest => String, |r| r.branch);
impl_root_request!(GitRepositoryBranchRenameRequest => (String, String), |r| (r.from, r.to));
impl_root_request!(GitRepositoryCommitRequest => String, |r| r.message);
impl_root_request!(GitRepositoryRemoteTransportRequest => String, |r| r.remote);
impl_root_request!(
    GitRepositoryCherryPickContinueRequest,
    GitRepositoryPullRequest,
    GitRepositoryRebaseContinueRequest,
    GitRepositoryRevertContinueRequest,
    GitRepositorySequenceAbortRequest,
);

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

macro_rules! impl_outcome_result {
    ($($res:ty),+ $(,)?) => {
        $(impl From<AdmittedRootOutcome> for $res {
            fn from(o: AdmittedRootOutcome) -> Self {
                Self {
                    project_id: o.project_id,
                    root_id: o.root_id,
                    transition_epoch: o.transition_epoch,
                    repositories: o.repositories,
                    error: o.error,
                }
            }
        })+
    };
}

impl_outcome_result!(GitRepositoryCheckoutResult, GitRepositoryCommitResult);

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

pub(crate) async fn run_validated_root_op<Req, P, R, V, F, Fut>(
    state: &AppState,
    request: Req,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
    validate: V,
    operation: F,
) -> AppResult<R>
where
    Req: AdmittedRootRequest,
    R: From<AdmittedRootOutcome>,
    V: FnOnce(Req::Payload) -> AppResult<P>,
    F: FnOnce(Workspace, P) -> Fut,
    Fut: Future<Output = AppResult<()>>,
{
    let (project_id, root_id, raw) = request.into_root_parts();
    check_root_identity(&project_id, &root_id, labels)?;
    let payload = validate(raw)?;
    let admitted = admit_root(
        state,
        &project_id,
        &root_id,
        expected_transition_epoch,
        labels,
    )
    .await?;
    let error = effect_unknown_error(
        Box::pin(operation(admitted.workspace, payload)).await,
        labels,
    )?;
    Ok(R::from(AdmittedRootOutcome {
        project_id,
        root_id,
        transition_epoch: *admitted.transition_epoch,
        repositories: sage_git::index_status::index_project_status(admitted.repository_roots).await,
        error,
    }))
}

pub(crate) async fn run_git_root_command<Req, R, F, Fut>(
    state: &AppState,
    request: Req,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
    public_error: fn(&AppError) -> String,
    operation: F,
) -> Result<R, GitFileMutationCommandError>
where
    Req: AdmittedRootRequest,
    R: From<AdmittedRootOutcome>,
    F: FnOnce(Workspace, Req::Payload) -> Fut,
    Fut: Future<Output = AppResult<()>>,
{
    run_validated_root_op(
        state,
        request,
        expected_transition_epoch,
        labels,
        Ok,
        operation,
    )
    .await
    .map_err(|error| command_error(error, public_error))
}

pub(crate) fn checkout_command_error(error: AppError) -> GitFileMutationCommandError {
    match error {
        AppError::GitContainment {
            state: GitContainmentState::PotentiallyRunning,
            ..
        } => GitFileMutationCommandError::Containment {
            process_state: GitProcessState::PotentiallyRunning,
            message: format!(
                "A prior Git process may still be changing files in this repository. Restart Sage before retrying. {}",
                sage_acp_runtime::repository_mutation_guard::LEASE_KEPT
            ),
        },
        other => command_error(other, sage_git::public_error::checkout),
    }
}

pub(crate) async fn run_git_remote_transport(
    state: &AppState,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
    push: bool,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    let labels =
        GitCommandLabels::same(if push { "Git push" } else { "Git fetch" }, "fetch or push");
    run_validated_root_op(
        state,
        request,
        expected_transition_epoch,
        &labels,
        |remote| {
            if remote.is_empty() || remote.len() > MAX_GIT_REMOTE_NAME_BYTES {
                return Err(AppError::InvalidRequest(
                    "Git fetch and push require an exact listed remote name".into(),
                ));
            }
            Ok(remote)
        },
        |ws, remote| async move {
            if push {
                sage_git::remote_transport::push_listed_remote(&ws, &remote).await
            } else {
                sage_git::remote_transport::fetch_listed_remote(&ws, &remote).await
            }
        },
    )
    .await
    .map_err(|error| command_error(error, sage_git::public_error::remote_transport))
}

pub(crate) async fn run_git_checkout(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
    before_checkout: impl Future<Output = ()>,
) -> AppResult<GitRepositoryCheckoutResult> {
    let labels = GitCommandLabels::same("Git checkout", "checkout");
    run_validated_root_op(
        state,
        request,
        expected_transition_epoch,
        &labels,
        Ok,
        |ws, branch| async move {
            sage_acp_runtime::repository_mutation_guard::with_idle_repository(
                &state.database,
                &ws,
                sage_acp_runtime::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
                || async {
                    before_checkout.await;
                    sage_git::checkout::checkout_listed_local_branch(&ws, &branch).await
                },
            )
            .await
        },
    )
    .await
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
mod tests;
