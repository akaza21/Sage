use std::future::Future;
#[cfg(test)]
use std::time::Duration;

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
use sage_workbench_store::project_registry::ProjectRegistryStore;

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
        Self {
            subject: name,
            requested: name,
            outcome,
        }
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
    let (project_id, root_id, payload) = request.into_root_parts();
    run_on_admitted_root(
        state,
        project_id,
        root_id,
        expected_transition_epoch,
        labels,
        move |workspace| operation(workspace, payload),
    )
    .await
    .map_err(|error| command_error(error, public_error))
}

const CHECKOUT_LABELS: GitCommandLabels<'static> =
    GitCommandLabels::same("Git checkout", "checkout");

const COMMIT_LABELS: GitCommandLabels<'static> = GitCommandLabels::same("Git commit", "commit");

pub(crate) fn checkout_command_error(error: AppError) -> GitFileMutationCommandError {
    match error {
        AppError::GitContainment { state, .. } => GitFileMutationCommandError::Containment {
            process_state: process_state(state),
            message: match state {
                GitContainmentState::TerminatedUnreaped => {
                    sage_git::public_error::containment().into()
                }
                GitContainmentState::PotentiallyRunning => format!(
                    "A prior Git process may still be changing files in this repository. Restart Sage before retrying. {}",
                    sage_acp_runtime::repository_mutation_guard::LEASE_KEPT
                ),
            },
        },
        error => GitFileMutationCommandError::Failed {
            message: sage_git::public_error::checkout(&error),
        },
    }
}

pub(crate) async fn checkout_git_local_branch_inner(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryCheckoutResult> {
    checkout_git_local_branch_with(
        state,
        request,
        expected_transition_epoch,
        std::future::ready(()),
    )
    .await
}

pub(crate) async fn checkout_git_local_branch_with(
    state: &AppState,
    request: GitRepositoryCheckoutRequest,
    expected_transition_epoch: u64,
    before_checkout: impl Future<Output = ()>,
) -> AppResult<GitRepositoryCheckoutResult> {
    let (project_id, root_id, branch) = request.into_root_parts();
    run_on_admitted_root(
        state,
        project_id,
        root_id,
        expected_transition_epoch,
        &CHECKOUT_LABELS,
        |workspace| async move {
            sage_acp_runtime::repository_mutation_guard::with_idle_repository(
                &state.database,
                &workspace,
                sage_acp_runtime::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
                || async {
                    before_checkout.await;
                    sage_git::checkout::checkout_listed_local_branch(&workspace, &branch).await
                },
            )
            .await
        },
    )
    .await
}

pub(crate) fn commit_command_error(error: AppError) -> GitFileMutationCommandError {
    command_error(error, sage_git::public_error::commit)
}

pub(crate) async fn commit_git_repository_inner(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
) -> AppResult<GitRepositoryCommitResult> {
    commit_git_repository_inner_with_policy_override(
        state,
        request,
        expected_transition_epoch,
        None,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn commit_git_repository_inner_with_timeout(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
    mutation_timeout: Duration,
) -> AppResult<GitRepositoryCommitResult> {
    commit_git_repository_inner_with_policy_override(
        state,
        request,
        expected_transition_epoch,
        Some(sage_git::process::GitProcessPolicy::post_spawn_failure(
            mutation_timeout,
        )),
    )
    .await
}

pub(crate) async fn commit_git_repository_inner_with_policy_override(
    state: &AppState,
    request: GitRepositoryCommitRequest,
    expected_transition_epoch: u64,
    process_policy: Option<sage_git::process::GitProcessPolicy>,
) -> AppResult<GitRepositoryCommitResult> {
    check_root_identity(&request.project_id, &request.root_id, &COMMIT_LABELS)?;
    let message = sage_git::commit::normalize_message(&request.message)?;
    run_on_admitted_root(
        state,
        request.project_id,
        request.root_id,
        expected_transition_epoch,
        &COMMIT_LABELS,
        |workspace| async move {
            match process_policy {
                Some(policy) => {
                    sage_git::commit::commit_staged_with_policy(&workspace, &message, policy).await
                }
                None => sage_git::commit::commit_staged(&workspace, &message).await,
            }
        },
    )
    .await
}

pub(crate) async fn transport_git_remote_inner(
    state: &AppState,
    request: GitRepositoryRemoteTransportRequest,
    expected_transition_epoch: u64,
    push: bool,
) -> Result<GitRepositoryRemoteTransportResult, GitFileMutationCommandError> {
    let name = if push { "Git push" } else { "Git fetch" };
    let labels = GitCommandLabels::same(name, "fetch or push");
    let GitRepositoryRemoteTransportRequest {
        project_id,
        root_id,
        remote,
    } = request;
    async {
        check_root_identity(&project_id, &root_id, &labels)?;
        if remote.is_empty() || remote.len() > MAX_GIT_REMOTE_NAME_BYTES {
            return Err(AppError::InvalidRequest(
                "Git fetch and push require an exact listed remote name".into(),
            ));
        }
        run_on_admitted_root(
            state,
            project_id,
            root_id,
            expected_transition_epoch,
            &labels,
            |workspace| async move {
                if push {
                    sage_git::remote_transport::push_listed_remote(&workspace, &remote).await
                } else {
                    sage_git::remote_transport::fetch_listed_remote(&workspace, &remote).await
                }
            },
        )
        .await
    }
    .await
    .map_err(|error| command_error(error, sage_git::public_error::remote_transport))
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
