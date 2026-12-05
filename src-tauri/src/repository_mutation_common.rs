//! Shared admission and error mapping for root-scoped Git repository commands.
//!
//! Every command keeps its own `#[tauri::command]` entry point, request/result
//! types and user-facing wording; this module owns only the repeated checks
//! (bounded identities, transition epoch, active Project, registered root) and
//! the typed error projection.
use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_domain::file_operations::{
    GitFileMutationCommandError, GitFileMutationError, GitFileMutationErrorKind, GitProcessState,
};
use sage_workspace::Workspace;
use tokio::sync::RwLockWriteGuard;

use crate::project_registry::ProjectRegistryStore;
use crate::state::AppState;

const MAX_GIT_PROJECT_ID_BYTES: usize = 512;
const MAX_GIT_ROOT_ID_BYTES: usize = 512;

/// The wording one command uses in its admission errors.
pub(crate) struct GitCommandLabels<'a> {
    /// Leads identity and ownership errors, e.g. `Git pull` or `Continue rebase`.
    pub subject: &'a str,
    /// Ends the stale-epoch error, e.g. `Git pull` or `rebase continue`.
    pub requested: &'a str,
    /// Names the operation in the uncertain-outcome error, e.g. `pull`.
    pub outcome: &'a str,
}

/// An admitted root: the transition epoch stays held until the result is built.
pub(crate) struct AdmittedGitRoot<'a> {
    pub transition_epoch: RwLockWriteGuard<'a, u64>,
    pub workspace: Workspace,
    pub repository_roots: Vec<(String, AppResult<Workspace>)>,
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

pub(crate) async fn admit_root<'a>(
    state: &'a AppState,
    project_id: &str,
    root_id: &str,
    expected_transition_epoch: u64,
    labels: &GitCommandLabels<'_>,
) -> AppResult<AdmittedGitRoot<'a>> {
    let subject = labels.subject;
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
            "{subject} does not belong to the active Project"
        )));
    }
    let roots = state.database.root_records(project_id)?;
    let target = roots
        .iter()
        .find(|root| root.id == root_id)
        .ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "{subject} root does not belong to the active Project"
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

/// Turns an uncertain Git effect into a typed result error; other failures
/// stay command errors.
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

pub(crate) fn process_state(state: GitContainmentState) -> GitProcessState {
    match state {
        GitContainmentState::TerminatedUnreaped => GitProcessState::TerminatedUnreaped,
        GitContainmentState::PotentiallyRunning => GitProcessState::PotentiallyRunning,
    }
}

/// Projects a command failure through `public` without leaking raw Git output.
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
